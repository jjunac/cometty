//! PTY drain + resize plumbing.

use std::time::{Duration, Instant};

use super::App;
use crate::pty::PtyEvent;

use super::scheduling::MAX_DRAIN_TIME;

/// A pane that produced output this drain, for the post-drain bookkeeping.
struct TouchedPane {
    tab: usize,
    pane: u64,
    /// OSC 7501 record version before the first chunk.
    status_before: u64,
    /// Its output asked for attention (bell, notification, …).
    attention: bool,
}

/// Output and exits collected during one fair-drain pass before post-drain
/// updates and exit reconciliation mutate tab indices.
struct DrainBatch {
    drained_bytes: usize,
    titles_before: Vec<Option<String>>,
    /// Per touched pane: its OSC 7501 record version at its first chunk,
    /// and whether its output asked for attention (bell, notification, …).
    touched: Vec<TouchedPane>,
    /// OSC 52 requests leave the terminal (which owns no clipboard), but
    /// the app-wide arboard handle is borrowed mutably: collect first,
    /// apply after the tab loop.
    clipboard_ops: Vec<(usize, u64, crate::term::ClipboardOp)>,
    /// Panes whose shell exited: (tab index, pane id). A tab closes once
    /// its last pane goes; an earlier pane just gives its space away.
    exited: Vec<(usize, u64)>,
}

/// Outcome of reconciling exited panes and tabs at the end of a drain pass.
struct ExitReconcile {
    all_closed: bool,
    removed: bool,
    panes_removed: bool,
}

impl App {
    pub(crate) fn scroll_terminal(&mut self, delta: isize) {
        if delta == 0 {
            return;
        }
        if self
            .active_tab_mut()
            .is_some_and(|t| t.terminal.scroll_by(delta))
        {
            self.request_redraw();
        }
    }

    /// Drain all tabs' PTY output into their terminals.
    /// Returns true when no tabs remain (shell of the last tab exited)
    /// and the caller should exit the event loop.
    pub(crate) fn drain_pty(&mut self) -> bool {
        self.drain_pty_inner(true)
    }

    pub(crate) fn drain_pty_before_frame(&mut self) -> bool {
        self.drain_pty_inner(false)
    }

    fn drain_pty_inner(&mut self, request_frame: bool) -> bool {
        self.collect_input_notices(request_frame);
        self.pty_pending = self.pty_work_pending();
        if !self.pty_pending || self.pty_schedule.exhausted(Duration::ZERO) {
            return self.tabs.is_empty();
        }
        let _timing = crate::perf::measure(crate::perf::Metric::Drain);
        let start = Instant::now();
        let batch = self.drain_fair_quanta(start);
        let (chrome_changed, cwd_changed) = self.apply_post_drain_updates(
            &batch.titles_before,
            &batch.touched,
            batch.clipboard_ops,
        );
        let exits = self.reconcile_exited_panes_and_tabs(batch.exited, cwd_changed);
        if exits.all_closed {
            return true;
        }
        self.finish_drain_accounting_and_redraw(
            start,
            batch.drained_bytes,
            &batch.touched,
            chrome_changed,
            exits,
            request_frame,
        );
        false
    }

    fn collect_input_notices(&mut self, request_frame: bool) {
        let mut notice_changed = false;
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            for pane in &mut tab.panes {
                if let Some(notice) = pane.pty.take_input_notice() {
                    if pane.input_notice.as_ref() != Some(&notice) {
                        log::warn!("tab {} pane {}: {notice}", tab.id, pane.id);
                    }
                    pane.input_notice = Some(notice);
                    notice_changed |= i == self.active;
                }
            }
        }
        if notice_changed && request_frame && !self.visuals_suspended() {
            self.request_redraw();
        }
    }

    fn drain_fair_quanta(&mut self, start: Instant) -> DrainBatch {
        let mut batch = DrainBatch {
            drained_bytes: 0,
            titles_before: vec![None; self.tabs.len()],
            touched: Vec::new(),
            clipboard_ops: Vec::new(),
            exited: Vec::new(),
        };
        let mut empty_visits = 0;
        // One chunk per visit is the per-tab quantum, taken from the pane the
        // tab's own weighted order picks. The persistent orders also survive
        // an expensive callback that overshoots the deadline.
        while !self.pty_schedule.exhausted(start.elapsed()) {
            let Some(i) = self.pty_schedule.next_tab(self.tabs.len(), self.active) else {
                break;
            };
            match self.poll_tab_pane(i, &batch.exited) {
                Some((index, PtyEvent::Data(bytes))) => {
                    empty_visits = 0;
                    self.process_pty_chunk(i, index, &bytes, &mut batch);
                }
                Some((index, PtyEvent::Exit)) => {
                    let pane_id = self.tabs[i].panes[index].id;
                    log::info!("shell exited (tab {i}, pane {pane_id})");
                    batch.exited.push((i, pane_id));
                    empty_visits += 1;
                }
                None => empty_visits += 1,
            }
            // A weighted round visits every queue within at most 2N slots.
            if empty_visits >= self.tabs.len().saturating_mul(2) {
                break;
            }
        }
        batch
    }

    fn poll_tab_pane(
        &mut self,
        tab_idx: usize,
        exited: &[(usize, u64)],
    ) -> Option<(usize, PtyEvent)> {
        let tab = &mut self.tabs[tab_idx];
        let pane_count = tab.panes.len();
        let focus_index = tab.focus_index();
        let first = tab.pane_order.next_tab(pane_count, focus_index);
        for step in 0..pane_count {
            let index = (first.unwrap_or(0) + step) % pane_count;
            let pane = &mut tab.panes[index];
            if !pane.pty.reply_blocked()
                && let Some(reply) = pane.pending_reply.take()
            {
                pane.pending_reply = pane.pty.reply(reply);
            }
            let event = if exited.contains(&(tab_idx, pane.id)) || pane.pty.reply_blocked() {
                None
            } else {
                pane.pty.try_recv()
            };
            match event {
                Some(event) => return Some((index, event)),
                None => pane.last_service = None,
            }
        }
        None
    }

    fn process_pty_chunk(
        &mut self,
        tab_idx: usize,
        pane_idx: usize,
        bytes: &[u8],
        batch: &mut DrainBatch,
    ) {
        if batch.titles_before[tab_idx].is_none() {
            batch.titles_before[tab_idx] = Some(self.title_for_tab(tab_idx, &self.tabs[tab_idx]));
        }
        let active_tab = tab_idx == self.active;
        let tab = &mut self.tabs[tab_idx];
        let tab_id = tab.id;
        let pane = &mut tab.panes[pane_idx];
        let pane_id = pane.id;
        if !batch.touched.iter().any(|t| t.pane == pane_id) {
            batch.touched.push(TouchedPane {
                tab: tab_idx,
                pane: pane_id,
                status_before: pane.terminal.status().version(),
                attention: false,
            });
        }
        let now = Instant::now();
        if crate::perf::enabled()
            && let Some(last) = pane.last_service.replace(now)
        {
            crate::perf::tab_duration(
                tab_id,
                crate::perf::TabMetric::ServiceGap,
                now.saturating_duration_since(last),
            );
        }
        if let Some(input) = pane.last_key_write.take() {
            let elapsed = now.saturating_duration_since(input);
            if elapsed <= Duration::from_secs(2) {
                crate::perf::tab_duration(tab_id, crate::perf::TabMetric::InputOutput, elapsed);
                log::debug!("input-to-first-output tab={tab_id} {elapsed:?}");
            }
        }
        batch.drained_bytes = batch.drained_bytes.saturating_add(bytes.len());
        self.pty_schedule.add_bytes(bytes.len());
        pane.title_dirty = true;
        let before = pane.terminal.grid().version;
        let evicted_before = pane.terminal.grid().history_dropped();
        {
            let _timing = crate::perf::measure(crate::perf::Metric::Parse);
            pane.terminal.feed(bytes);
        }
        let evicted = pane
            .terminal
            .grid()
            .history_dropped()
            .saturating_sub(evicted_before);
        pane.rebase_selection(evicted as usize);
        crate::perf::add(crate::perf::Metric::ParsedBytes, bytes.len());
        // Query replies (DA / CPR / DSR / DECRQM) flow back.
        let reply = pane.terminal.take_response();
        if !reply.is_empty() {
            pane.pending_reply = pane.pty.reply(reply);
        }
        batch.clipboard_ops.extend(
            pane.terminal
                .take_clipboard()
                .into_iter()
                .map(|op| (tab_idx, pane_id, op)),
        );
        // Coalesced per drain: a BEL storm is one signal.
        let wants_attention = pane.terminal.take_attention();
        if before != pane.terminal.grid().version {
            pane.visual_dirty = true;
            // Keep the oldest unpresented output stamp, not
            // the most recent chunk in a continuous flood.
            if active_tab {
                pane.last_output.get_or_insert(now);
            }
        }
        let in_sync = pane.terminal.in_sync();
        pane.sync.update(in_sync, now);
        if let Some(t) = batch.touched.iter_mut().find(|t| t.pane == pane_id) {
            t.attention |= wants_attention;
        }
    }

    fn apply_post_drain_updates(
        &mut self,
        titles_before: &[Option<String>],
        touched: &[TouchedPane],
        clipboard_ops: Vec<(usize, u64, crate::term::ClipboardOp)>,
    ) -> (bool, bool) {
        let mut chrome_changed = false;
        let mut cwd_changed = false;
        for (i, before) in titles_before.iter().enumerate() {
            if let Some(before) = before {
                // Metadata queries stay off the render path and run once
                // per touched pane, not once per scheduling quantum.
                let displayed = i == self.active;
                let tab = &mut self.tabs[i];
                let refresh = tab.refresh_title(displayed);
                cwd_changed |= refresh.cwd_changed;
                chrome_changed |= refresh.chrome_changed;
                chrome_changed |= *before != self.title_for_tab(i, &self.tabs[i]);
            }
        }
        for t in touched {
            let i = t.tab;
            // Panes can exit mid-drain; indices are still those of the loop.
            let Some(pane) = self.tabs[i].pane_mut(t.pane) else {
                continue;
            };
            // New output invalidates a finished selection; a drag in
            // progress survives (selecting under streaming output).
            if pane.visual_dirty
                && super::selection_view::should_clear_selection_for(pane.selecting)
            {
                pane.clear_selection();
                pane.is_alt = pane.terminal.grid().is_alt();
            }
            // Badge counts (after `refresh_title` dropped a finished
            // job's records) and attention, while indices still match.
            let status_changed = pane.terminal.status().version() != t.status_before;
            chrome_changed |= status_changed;
            if t.attention {
                chrome_changed |= self.tab_wants_attention_from(i, Some(t.pane), Instant::now());
            } else if status_changed && super::tab::tab_is_seen(i, self.active, self.focused) {
                // A result re-reported while the user watches is read.
                self.tab_seen(i);
            }
        }
        let active_output = titles_before.get(self.active).is_some_and(Option::is_some);
        if active_output {
            self.sync_window_title();
        }
        // Apply OSC 52 requests while tab indices still match (a tab
        // removed below could shift another tab's reply target).
        if !clipboard_ops.is_empty() {
            self.handle_clipboard_ops(clipboard_ops);
        }
        (chrome_changed, cwd_changed)
    }

    fn reconcile_exited_panes_and_tabs(
        &mut self,
        mut exited: Vec<(usize, u64)>,
        cwd_changed: bool,
    ) -> ExitReconcile {
        // Remove exited panes, then tabs left without any, from the back so
        // indices stay valid; restore the displayed tab's identity (a peek
        // may survive) and the foreground/background partition.
        exited.sort_unstable();
        exited.dedup();
        let mut exited_tabs: Vec<usize> = Vec::new();
        let mut panes_removed = false;
        for &(i, pane_id) in &exited {
            if self.tabs[i].remove_pane(pane_id) {
                panes_removed = true;
                if i == self.active {
                    // The sibling that took the space is what the user sees
                    // now: any selection or reported-mouse state is stale.
                    self.mouse_reported = None;
                    self.last_mouse_report = None;
                }
            } else if !exited_tabs.contains(&i) {
                exited_tabs.push(i);
            }
        }
        exited_tabs.sort_unstable();
        let removed = !exited_tabs.is_empty();
        let active_before = self.tabs.get(self.active).map(|tab| tab.id);
        let was_peeking = self.is_peeking();
        for i in exited_tabs.iter().rev() {
            self.tabs.remove(*i);
        }
        if removed {
            self.reconcile_tab_drag();
        }
        if removed || panes_removed {
            self.reconcile_confirm_close();
            self.reconcile_tab_hover();
        }
        if removed || panes_removed || cwd_changed {
            self.session_changed();
        }
        if self.tabs.is_empty() {
            return ExitReconcile {
                all_closed: true,
                removed,
                panes_removed,
            };
        }
        if removed {
            self.reconcile_removed_tabs(active_before, was_peeking, exited_tabs[0]);
            self.pty_schedule.removed(&exited_tabs, self.tabs.len());
            if let Some(renderer) = self.renderer.as_mut() {
                renderer.invalidate();
            }
            // Dropping to 1 tab hides the bar and hands space back.
            self.sync_tab_sizes();
        } else if panes_removed {
            if let Some(renderer) = self.renderer.as_mut() {
                renderer.invalidate();
            }
            // The sibling inherits the closed pane's rectangle.
            self.sync_tab_sizes();
        }
        ExitReconcile {
            all_closed: false,
            removed,
            panes_removed,
        }
    }

    fn finish_drain_accounting_and_redraw(
        &mut self,
        start: Instant,
        drained_bytes: usize,
        touched: &[TouchedPane],
        chrome_changed: bool,
        exits: ExitReconcile,
        request_frame: bool,
    ) {
        self.pty_pending = self.pty_work_pending();
        let drain_elapsed = start.elapsed();
        self.pty_schedule.finish_call(drain_elapsed);
        if self.pty_pending && self.pty_schedule.exhausted(Duration::ZERO) {
            crate::perf::add(crate::perf::Metric::DrainYield, 1);
        }
        if drained_bytes > 0
            && drain_elapsed >= MAX_DRAIN_TIME
            && self
                .last_slow_drain
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(2))
        {
            self.last_slow_drain = Some(Instant::now());
            log::debug!("slow pty drain {drain_elapsed:?} ({drained_bytes}B)");
        }
        // Parsing continuation is scheduled separately by about_to_wait;
        // queued background bytes are not a reason to present the active view.
        let now = Instant::now();
        let visible_changed = self.tabs.get(self.active).is_some_and(|tab| {
            touched.iter().any(|t| {
                t.tab == self.active
                    && tab.pane(t.pane).is_some_and(|pane| {
                        pane.visual_dirty && !pane.selecting && !pane.sync.blocked(now)
                    })
            })
        });
        if request_frame && !self.visuals_suspended() {
            let output_due = visible_changed && self.output_presentation.dirty(Instant::now());
            if output_due {
                self.request_redraw_for(crate::perf::Metric::RequestOutput);
            } else if chrome_changed || exits.removed || exits.panes_removed {
                self.request_redraw_for(crate::perf::Metric::RequestChrome);
            }
        }
    }

    /// Whether any pane has parser work queued: output to parse or a reply
    /// waiting to be written (a reply-blocked pane waits for its writer).
    pub(crate) fn pty_work_pending(&self) -> bool {
        self.tabs.iter().any(|tab| {
            tab.panes.iter().any(|pane| {
                !pane.pty.reply_blocked()
                    && (pane.pty.output_pending() || pane.pending_reply.is_some())
            })
        })
    }

    pub(crate) fn sync_scale_factor(&mut self) -> f32 {
        let scale = self
            .window
            .as_ref()
            .map(|w| w.scale_factor() as f32)
            .unwrap_or(1.0);
        if let Some(r) = self.renderer.as_mut() {
            r.set_scale_factor(scale);
        }
        scale
    }

    pub(crate) fn apply_resize(&mut self, width: u32, height: u32, scale: f32) {
        if width == 0 || height == 0 {
            return;
        }
        // Display-sized drawables need the macOS fullscreen stripe
        // workaround; tell the renderer before it configures the surface.
        let fullscreen = self
            .window
            .as_ref()
            .is_some_and(|w| super::is_fullscreen_like(w, width, height));
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        renderer.set_scale_factor(scale);
        renderer.resize(width, height, fullscreen);
        let geo = super::panes::PaneGeometry::new(
            (width, height),
            scale,
            self.tabs.len(),
            (renderer.cell_width, renderer.line_height),
            (
                &self.config.tabbar,
                &self.config.terminal,
                &self.config.panes,
            ),
        );
        for tab in &mut self.tabs {
            if tab.apply_layout(&geo) {
                log::debug!(
                    "tab {} panes resized (window {width}x{height} @ {scale}x, area {}x{})",
                    tab.id,
                    geo.area.w,
                    geo.area.h
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::scheduling::{MAX_DRAIN_BYTES, drain_budget_exceeded};

    fn app() -> App {
        let mut config = crate::config::Config::default();
        config.clipboard.osc52 = "off".into();
        App::new(
            None,
            crate::theme::Theme::default(),
            config,
            crate::app::AppStartup {
                config_path_override: None,
                cli_theme: None,
                config_corrupt: false,
            },
            std::sync::Arc::new(std::sync::Mutex::new(crate::logbuf::LogBuffer::new(1000))),
        )
    }

    fn add_tab(app: &mut App) -> (impl Fn(PtyEvent) + use<>, crate::pty::input::InputReceiver) {
        let (pty, output, input) = crate::pty::test_support::session();
        let terminal = crate::term::Terminal::new(20, 2, crate::theme::Theme::default());
        let mut tab = crate::app::Tab::new(app.next_tab_id, terminal, pty);
        tab.visual_dirty = false; // model an already presented frame
        app.next_tab_id += 1;
        app.tabs.push(tab);
        (output, input)
    }

    fn finish_draining(app: &mut App) {
        for _ in 0..128 {
            app.pty_schedule.begin_turn();
            if app.drain_pty() || !app.pty_pending {
                return;
            }
        }
        panic!("stranded PTY continuation");
    }

    #[test]
    fn drained_output_routes_attention_badges_and_status_replies() {
        let mut app = app();
        let (background, background_input) = add_tab(&mut app);
        let (foreground, _) = add_tab(&mut app);
        app.active = 1;
        app.focused = true;
        // An unseen tab's bell storm and blocked report: one glow, records
        // kept for the badge, and the support query answered.
        background(PtyEvent::Data(
            b"\x07\x07\x1b]7501;?\x1b\\\x1b]7501;state=blocked:id=s1\x1b\\".to_vec(),
        ));
        finish_draining(&mut app);
        let started = app.tabs[0].attention.expect("unseen tab glows");
        assert_eq!(app.tabs[0].terminal.status().summary().blocked, 1);
        assert_eq!(
            background_input.try_recv().unwrap(),
            crate::progstatus::QUERY_REPLY
        );
        background(PtyEvent::Data(b"\x07".to_vec()));
        finish_draining(&mut app);
        assert_eq!(
            app.tabs[0].attention,
            Some(started),
            "no re-pulse in a burst"
        );
        assert_eq!(app.tab_labels()[0].glow, Some(started));
        assert_eq!(app.tab_labels()[0].status.blocked, 1);
        // The watched tab's results are read as they arrive.
        foreground(PtyEvent::Data(b"\x1b]7501;state=done\x1b\\\x07".to_vec()));
        finish_draining(&mut app);
        assert!(app.tabs[1].attention.is_none());
        assert_eq!(app.tabs[1].terminal.status().len(), 0);
    }

    /// The record sequence opencode's `program-status.ts` emits for one
    /// session: working, a permission prompt, answered, then finished.
    #[test]
    fn opencode_session_lifecycle_counts_blocked_then_infers_finished() {
        let mut app = app();
        let (opencode, _) = add_tab(&mut app);
        let (_watched, _) = add_tab(&mut app);
        app.active = 1;
        app.focused = true;
        let summary = |app: &App| app.tab_labels()[0].status;
        let feed = |app: &mut App, bytes: &str| {
            opencode(PtyEvent::Data(bytes.as_bytes().to_vec()));
            finish_draining(app);
        };
        // "Fix parser" / "Permission needs input", unpadded like OpenTUI.
        let title = "Rml4IHBhcnNlcg";
        feed(
            &mut app,
            &format!(
                "\x1b]7501;?\x1b\\\x1b]7501;state=working:id=ses_1:app=opencode:title={title}\x1b\\\
                 \x1b]7501;state=working:id=ses_1:app=opencode:title={title}\x1b\\"
            ),
        );
        assert_eq!(summary(&app).working, 1);
        assert!(app.tabs[0].attention.is_none(), "working is not attention");
        feed(
            &mut app,
            &format!(
                "\x1b]7501;state=blocked:id=ses_1:kind=permission:app=opencode:title={title}:\
                 msg=UGVybWlzc2lvbiBuZWVkcyBpbnB1dA\x1b\\\
                 \x1b]7501;state=blocked:id=ses_1:kind=permission:app=opencode:title={title}:\
                 msg=UGVybWlzc2lvbiBuZWVkcyBpbnB1dA\x1b\\"
            ),
        );
        assert_eq!(summary(&app).blocked, 1, "{:?}", summary(&app));
        assert_eq!(summary(&app).working, 0);
        assert!(app.tabs[0].attention.is_some());
        // Answered: back to working, then the session stops.
        feed(
            &mut app,
            &format!("\x1b]7501;state=working:id=ses_1:app=opencode:title={title}\x1b\\"),
        );
        app.tabs[0].attention = None;
        feed(
            &mut app,
            "\x1b]7501;state=clear:id=ses_1\x1b\\\x1b]7501;state=idle:app=opencode\x1b\\",
        );
        assert_eq!(
            summary(&app),
            crate::progstatus::StatusSummary {
                done: 1,
                ..Default::default()
            }
        );
        assert!(app.tabs[0].attention.is_some(), "a finished session glows");
        app.switch_tab(0);
        assert_eq!(summary(&app), crate::progstatus::StatusSummary::default());
    }

    #[test]
    fn background_output_does_not_dirty_or_clear_the_active_view_or_steal_input_stamp() {
        let mut app = app();
        let (background, _) = add_tab(&mut app);
        let (_foreground, _) = add_tab(&mut app);
        app.active = 1;
        let selection = crate::selection::Selection::new(crate::selection::CellPos { x: 0, y: 0 });
        app.tabs[1].selection = Some(selection);
        app.tabs[1].last_key_write = Some(Instant::now());
        background(PtyEvent::Data(b"background output".to_vec()));
        finish_draining(&mut app);
        assert!(app.tabs[0].visual_dirty);
        assert!(!app.tabs[1].visual_dirty);
        assert_eq!(app.tabs[1].selection, Some(selection));
        assert!(app.tabs[1].last_key_write.is_some());
        assert!(app.tabs[1].last_output.is_none());
    }

    #[test]
    fn budget_continuation_and_replies_work_while_occluded_dragging_and_synchronized() {
        let mut app = app();
        let (output, input) = add_tab(&mut app);
        app.occluded = true;
        app.tabs[0].selecting = true;
        output(PtyEvent::Data(b"\x1b[?2026hhel".to_vec()));
        output(PtyEvent::Data(b"lo\x1b[6n".to_vec()));
        app.pty_schedule.add_bytes(MAX_DRAIN_BYTES);
        assert!(!app.drain_pty());
        assert!(app.pty_pending);
        assert!(input.try_recv().is_err());
        finish_draining(&mut app);
        assert_eq!(input.try_recv().unwrap(), b"\x1b[1;6R");
        assert!(app.tabs[0].selecting);
        assert!(app.tabs[0].sync.deadline().is_some());
        assert_eq!(app.tabs[0].terminal.grid().cell(0, 0).unwrap().ch, 'h');
        output(PtyEvent::Data(b"\x1b[?2026l".to_vec()));
        finish_draining(&mut app);
        assert!(app.tabs[0].sync.deadline().is_none());
        assert!(app.tabs[0].visual_dirty);
    }

    #[test]
    fn out_of_order_exits_keep_reply_targets_and_surviving_tab_identity() {
        let mut app = app();
        let (first, _) = add_tab(&mut app);
        let (second, _) = add_tab(&mut app);
        let (third, replies) = add_tab(&mut app);
        let (_survivor, survivor_input) = add_tab(&mut app);
        app.active = 2;
        // Keep the reply target alive while earlier tabs exit and shift its
        // index. Once it too exits, shutdown deliberately cancels unsent input.
        third(PtyEvent::Data(b"\x1b[6n\x1b]52;c;?\x07".to_vec()));
        first(PtyEvent::Exit);
        second(PtyEvent::Exit);
        finish_draining(&mut app);
        assert_eq!(replies.try_recv().unwrap(), b"\x1b[1;1R");
        assert!(replies.try_recv().is_err()); // clipboard policy was preserved
        assert!(survivor_input.try_recv().is_err());
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tabs[0].id, 2);
        assert_eq!(app.active, 0);
        third(PtyEvent::Exit);
        finish_draining(&mut app);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].id, 3);
        assert_eq!(app.active, 0);
    }

    #[test]
    fn pty_exit_during_a_tab_drag_retains_neighbours_but_cancels_a_vanished_source() {
        let mut app = app();
        let (first, _) = add_tab(&mut app);
        let (source, _) = add_tab(&mut app);
        let (_last, _) = add_tab(&mut app);
        app.tab_drag
            .begin(Some((1, [100.0, 5.0, 200.0, 35.0])), [150.0, 20.0]);
        app.on_cursor_moved(350.0, 20.0);
        assert_eq!(app.tabs[app.active].id, 1);
        first(PtyEvent::Exit);
        finish_draining(&mut app);
        assert_eq!(app.tab_drag.source(), Some(1));
        assert_eq!(app.tabs[app.active].id, 1);
        source(PtyEvent::Exit);
        finish_draining(&mut app);
        assert_eq!(app.tab_drag.source(), None);
        assert!(app.tab_drag.captures_pointer());
        assert!(app.tab_drag.release());
        assert!(app.tab_drag.suppress_clicks());
        assert_eq!(app.tabs[app.active].id, 2);
    }

    #[test]
    fn drain_budget_trips_on_bytes_or_time() {
        assert!(!drain_budget_exceeded(0, Duration::ZERO));
        assert!(!drain_budget_exceeded(MAX_DRAIN_BYTES - 1, Duration::ZERO));
        assert!(drain_budget_exceeded(MAX_DRAIN_BYTES, Duration::ZERO));
        assert!(drain_budget_exceeded(MAX_DRAIN_BYTES + 1, Duration::ZERO));
        assert!(drain_budget_exceeded(0, MAX_DRAIN_TIME));
        assert!(drain_budget_exceeded(
            0,
            MAX_DRAIN_TIME + Duration::from_millis(1)
        ));
    }

    #[test]
    fn output_clears_selection_only_outside_drag() {
        // The `drain_pty` guard: a completed (or absent) selection clears
        // on output, a mid-drag one survives.
        assert!(super::super::selection_view::should_clear_selection_for(
            false
        ));
        assert!(!super::super::selection_view::should_clear_selection_for(
            true
        ));
    }

    #[test]
    fn osc133_command_completion_sets_bg_attention_and_expires_osc7501_in_one_burst() {
        let mut app = app();
        let (parked_out, _) = add_tab(&mut app);
        let (_fg_out, _) = add_tab(&mut app);
        app.active = 1;
        app.focused = true;
        app.park_tab(app.tabs[0].id);
        let parked_idx = app.tabs.iter().position(|t| t.background).unwrap();

        // A command starting and finishing inside one drain burst (e.g. a fast
        // builtin or remote SSH command) still marks the unseen parked tab as
        // needing attention and drops stale OSC 7501 working records.
        parked_out(PtyEvent::Data(
            b"\x1b]133;A\x07$ work\r\n\x1b]133;C\x07\x1b]7501;state=working:id=t1\x1b\\\
              done\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ "
                .to_vec(),
        ));
        finish_draining(&mut app);
        assert!(!app.tabs[parked_idx].running);
        assert!(
            app.tabs[parked_idx].bg_attention,
            "unseen parked tab should flag completion"
        );
        assert_eq!(app.tabs[parked_idx].terminal.status().len(), 0);
        assert!(
            app.tabs[parked_idx].attention.is_none(),
            "ordinary OSC 133 completion must not trigger foreground tab glow"
        );
    }
}
