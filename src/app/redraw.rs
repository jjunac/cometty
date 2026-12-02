//! Redraw path: resize apply, PTY drain, render-param gathering.

use std::time::{Duration, Instant};

use super::App;
use crate::renderer;

/// Resolve egui's requested next-frame delay into an absolute deadline.
/// `Duration::MAX` means "no frame pending" (the UI is idle); a zero delay
/// is applied by the caller as an immediate repaint, never stored.
fn egui_deadline(now: Instant, delay: Duration) -> Option<Instant> {
    if delay == Duration::MAX {
        None
    } else {
        now.checked_add(delay)
    }
}

/// Per-pane scalars gathered for one frame, so the heavy row snapshots can
/// stay borrowed in `App::snapshots` while panes are borrowed mutably.
struct PaneFrame {
    id: u64,
    rect: crate::panes::Rect,
    cursor: (usize, usize),
    cursor_visible: bool,
    cursor_shape: crate::grid::CursorShape,
    total: usize,
    visible: usize,
    offset: usize,
    is_alt: bool,
    selection: Option<((usize, usize), (usize, usize))>,
    prompts: Option<crate::prompt::PromptMarksView>,
    attention: bool,
}

impl App {
    /// Render one frame and apply returned overlay actions. Returns `true` when
    /// an action (such as confirming Quit / Close Window, or closing the last
    /// tab) requests exiting the event loop.
    pub(crate) fn on_redraw(&mut self) -> bool {
        let _timing = crate::perf::measure(crate::perf::Metric::RedrawTotal);
        self.output_presentation.begin_frame();
        crate::perf::add(crate::perf::Metric::Redraw, 1);
        if self.visuals_suspended() {
            // Keep transport/replies/exits live while skipping visual work.
            let exited = self.drain_pty();
            crate::perf::add(crate::perf::Metric::Skipped, 1);
            return exited;
        }
        // Scale can change without a Resized event (monitor move), so
        // always sync before applying a pending resize.
        let current_scale = self.sync_scale_factor();
        if let Some((w, h)) = self.pending_resize.take() {
            let scale = self.pending_scale.take().unwrap_or(current_scale);
            self.apply_resize(w, h, scale);
        }
        // Divider drags / key resizes changed pane ratios: resize terminals
        // and PTYs once per frame, before any output is fed for it.
        if std::mem::take(&mut self.pane_layout_dirty) {
            self.sync_tab_sizes();
        }
        // Preserve resize-before-feed ordering for visible frames.
        if self.drain_pty_before_frame() {
            return true;
        }
        // Where each visible pane goes; none before the window exists.
        let Some(layout) = self.visible_layout() else {
            return self.tabs.is_empty();
        };
        let active = self.active;
        let Some(focus_id) = self.tabs.get(active).map(|tab| tab.tree.focus()) else {
            return self.tabs.is_empty();
        };
        // Synchronized output holds a pane's presentation: every source of
        // RedrawRequested observes it, including blink/chrome events, and the
        // explicit, bounded sync deadline releases it even if the end marker
        // is missing. A held pane keeps its last snapshot while the others
        // update; only when every visible pane is held is the frame skipped.
        let mut held: Vec<u64> = Vec::new();
        if let Some(tab) = self.tabs.get_mut(active) {
            let now = Instant::now();
            for &(id, _) in &layout.panes {
                if let Some(pane) = tab.pane_mut(id) {
                    pane.sync.update(pane.terminal.in_sync(), now);
                    if pane.sync.blocked(now) {
                        held.push(id);
                    }
                }
            }
        }
        if !layout.panes.is_empty() && held.len() == layout.panes.len() {
            crate::perf::add(crate::perf::Metric::Skipped, 1);
            return false;
        }
        let frame_start = Instant::now();
        // Defensive: alt switches always drop the selection.
        if let Some(tab) = self.tabs.get_mut(active) {
            for pane in &mut tab.panes {
                let alt_now = pane.terminal.grid().is_alt();
                if alt_now != pane.is_alt {
                    pane.clear_selection();
                    pane.is_alt = alt_now;
                }
            }
        }

        // Find-bar matches follow the grid: recompute when stale (new
        // output, resize, tab switch) and reveal a freshly picked match.
        // A background refresh never scrolls on its own.
        self.refresh_search();

        // Link hint underlines for this frame (owned snapshot; `None` when
        // the hint modifier is not held and `underline = "hover"`).
        let link_hints = self.link_hint_view();
        // Highlight snapshot for the find bar (owned, so the tab can be
        // borrowed mutably for the overlay below).
        let search_view = self.search_view();
        let prompt_mode = self.prompt_indicator_mode();

        // Version-gated snapshots and the small per-pane scalars. The heavy
        // `rows` stay in `self.snapshots` and are borrowed for `render`
        // (disjoint from the `&mut` borrows below). A held pane keeps the
        // snapshot it already has.
        let mut frames: Vec<PaneFrame> = Vec::with_capacity(layout.panes.len());
        if let Some(tab) = self.tabs.get(active) {
            for &(id, rect) in &layout.panes {
                let Some(pane) = tab.pane(id) else {
                    continue;
                };
                let grid = pane.terminal.grid();
                let snapshot = self.snapshots.entry(id).or_default();
                if !held.contains(&id) || snapshot.version == u64::MAX {
                    snapshot.refresh(grid);
                }
                let cursor = grid.cursor();
                let style = pane.terminal.cursor_style();
                // Steady cursors (DECSCUSR 2/4/6) ignore the blink phase;
                // blinking shapes follow `self.cursor_visible`.
                let cursor_visible = pane.terminal.cursor_visible()
                    && pane.terminal.scroll_offset() == 0
                    // An unfocused pane keeps a steady (hollow) cursor.
                    && (!style.blinking || self.cursor_visible || id != focus_id);
                frames.push(PaneFrame {
                    id,
                    rect,
                    cursor: (cursor.x, cursor.y),
                    cursor_visible,
                    cursor_shape: style.shape,
                    total: grid.scrollback_len() + grid.rows(),
                    visible: grid.rows(),
                    offset: pane.terminal.scroll_offset(),
                    is_alt: grid.is_alt(),
                    selection: pane.selection.as_ref().and_then(|sel| {
                        crate::selection::selection_to_view(
                            sel,
                            grid.scrollback_len(),
                            grid.scroll_offset(),
                            grid.rows(),
                        )
                    }),
                    prompts: Some(pane.terminal.prompt_marks_view(prompt_mode))
                        .filter(|view| !view.is_empty()),
                    attention: pane.pane_attention,
                });
            }
        }
        // Panes no longer on screen release their copies.
        self.snapshots
            .retain(|id, _| layout.panes.iter().any(|(pane, _)| pane == id));
        let pane_zoomed = self
            .tabs
            .get(active)
            .is_some_and(|tab| tab.tree.zoomed().is_some());
        let focus_rect = layout.rect_of(focus_id);
        // Visible OSC 133 gutter tooltip (focused pane).
        let prompt_hover = match (self.chrome_hover, focus_rect) {
            (super::mouse::ChromeHover::PromptGutter(view_row), Some(rect)) => self
                .tabs
                .get(active)
                .and_then(|tab| tab.terminal.prompt_hover_at(view_row, prompt_mode))
                .map(|hover| (hover, rect)),
            _ => None,
        };
        let divider_rects: Vec<crate::panes::Rect> =
            layout.dividers.iter().map(|d| d.rect).collect();
        let (pane_dim, pane_focus_border) = (
            self.config.panes.inactive_dim,
            self.config.panes.focus_border,
        );
        // Keep the OS chrome in sync with the focused pane's OSC title.
        self.sync_window_title();
        // Owned: the overlay borrows titles while also taking
        // `&mut` to each pane's scrollbar. Parked tabs are listed by
        // the tray popover instead of the main strip.
        let labels = self.tab_labels();
        let background_labels = self.background_labels();
        let total_tabs = self.tabs.len();
        let active_is_background = self.tabs.get(active).is_some_and(|tab| tab.background);
        let active_foreground = (!active_is_background).then_some(active);
        let peeking = active_is_background.then(|| self.tabs[active].id);
        // App-wide, not per-tab: the same notice shows over every tab.
        let update_notice = self.update.notice();
        let tab_menu = self.tab_context_menu_view();
        let tab_hover_card = self.tab_hover_card_view();
        self.settings.history_usage = self.tabs.get(active).map(|tab| {
            let grid = tab.terminal.grid();
            (
                grid.scrollback_len(),
                grid.history_bytes(),
                grid.history_dropped(),
            )
        });

        // Snapshot for settings change detection: the overlay mutates
        // `self.config` in place during `render`; any diff is live-applied
        // and auto-saved afterwards (both Ok and surface-error paths).
        // Gated on the panel: idle frames skip the full `Config` clone.
        let config_before: Option<crate::config::Config> = if self.settings.open {
            Some(self.config.clone())
        } else {
            None
        };
        // Same idea for the find bar: the query field mutates the focused
        // pane's search in place during the frame; a change re-matches on the
        // next redraw. Closed bars can't edit, so skip that `String` clone too.
        let search_query_before: Option<String> = if self.search_open() {
            self.tabs.get(active).map(|t| t.search.query.clone())
        } else {
            None
        };
        // Borrow the cached rows (disjoint from the `&mut` borrows below).
        let (output, config_changed, query_changed) = {
            let (Some(renderer), Some(window)) = (self.renderer.as_mut(), self.window.as_ref())
            else {
                return false;
            };
            let Some(tab) = self.tabs.get_mut(active) else {
                return self.tabs.is_empty();
            };
            let mut views: Vec<renderer::PaneView<'_>> = Vec::with_capacity(frames.len());
            let mut search_panel = None;
            let mut input_notice = None;
            for pane in tab.panes.iter_mut() {
                let Some(frame) = frames.iter().find(|f| f.id == pane.id) else {
                    continue;
                };
                let Some(snapshot) = self.snapshots.get(&pane.id) else {
                    continue;
                };
                let focused = pane.id == focus_id;
                if focused {
                    search_panel = Some(&mut pane.search);
                    input_notice = pane.input_notice.as_deref();
                }
                views.push(renderer::PaneView {
                    id: pane.id,
                    rect: frame.rect,
                    rows: &snapshot.rows,
                    version: snapshot.version,
                    cursor: renderer::CursorCtx {
                        pos: frame.cursor,
                        visible: frame.cursor_visible,
                        shape: frame.cursor_shape,
                        focused: self.focused && focused,
                    },
                    highlights: renderer::HighlightCtx {
                        selection: frame.selection,
                        search: if focused {
                            search_view.as_deref()
                        } else {
                            None
                        },
                        links: if focused { link_hints.as_ref() } else { None },
                        prompts: frame.prompts.as_ref(),
                    },
                    focused,
                    attention: frame.attention,
                    scroll: renderer::PaneScroll {
                        ui: &mut pane.scrollbar,
                        total: frame.total,
                        visible: frame.visible,
                        offset: frame.offset,
                        is_alt: frame.is_alt,
                    },
                });
            }
            let Some(search_panel) = search_panel else {
                return false;
            };
            let result = renderer.render(
                &mut views,
                renderer::PaneChrome {
                    dividers: &divider_rects,
                    dim: pane_dim,
                    focus_border: pane_focus_border,
                    zoomed: pane_zoomed,
                },
                renderer::ScrollCtx {
                    window,
                    pane_zoomed,
                    tabs: &labels,
                    background_tabs: &background_labels,
                    active_tab: active_foreground,
                    peeking,
                    total_tabs,
                    bg_popover_open: self.bg_popover_open
                        && !self.settings.open
                        && !self.logs.open
                        && self.whatsnew.is_none()
                        && self.confirm_close.is_none(),
                    tab_menu,
                    tab_hover_card,
                    tab_drag: &mut self.tab_drag,
                    settings: &mut self.settings,
                    config: &mut self.config,
                    logs: &mut self.logs,
                    whatsnew: self.whatsnew.as_mut(),
                    log_buffer: &self.log_buffer,
                    search: search_panel,
                    input_notice,
                    update_notice: update_notice.as_ref(),
                    confirm_close: self.confirm_close.as_ref(),
                    prompt_hover: (self.confirm_close.is_none())
                        .then_some(prompt_hover)
                        .flatten(),
                },
            );
            self.output_presentation
                .finish_frame(frame_start, Instant::now());
            let out = match result {
                Ok(o) => o,
                Err(e) => {
                    // Surface lost / outdated is recoverable via resize.
                    log::warn!("render failed: {e:#}");
                    let s = window.inner_size();
                    let fullscreen =
                        super::is_fullscreen_like(window, s.width.max(1), s.height.max(1));
                    renderer.resize(s.width.max(1), s.height.max(1), fullscreen);
                    if let Some(before) = config_before.as_ref()
                        && self.config != *before
                    {
                        self.apply_settings_changes(before);
                        self.save_config_from_settings();
                    }
                    return false;
                }
            };
            // Did the frame mutate live state? Compare against the gated
            // snapshots (None = panel closed = no mutation possible).
            let cfg_changed = config_before
                .as_ref()
                .is_some_and(|before| self.config != *before);
            let q_changed = search_query_before.as_ref().is_some_and(|before| {
                self.tabs
                    .get(active)
                    .is_some_and(|t| t.search.query != *before)
            });
            (out, cfg_changed, q_changed)
        };
        if output.presented
            && let Some(tab) = self.tabs.get_mut(active)
        {
            for frame in &frames {
                if held.contains(&frame.id) {
                    continue;
                }
                let Some(pane) = tab.pane_mut(frame.id) else {
                    continue;
                };
                pane.visual_dirty = false;
                if let Some(t) = pane.last_output.take() {
                    let elapsed = t.elapsed();
                    crate::perf::tab_duration(
                        pane.id,
                        crate::perf::TabMetric::OutputPresent,
                        elapsed,
                    );
                }
            }
        }

        // egui's own next-frame request (hover fades, panel animations,
        // smooth scrolling, tooltips): zero means "right now" — every input
        // event repaints directly, so this only adds egui's settle pass. A
        // finite delay is scheduled for `about_to_wait`; `MAX` means the UI
        // is idle and the loop stays reactive (PTY output / cursor blink).
        let delay = output
            .egui_repaint_delay
            .min(output.retry_after.unwrap_or(Duration::MAX));
        if delay.is_zero() {
            self.egui_repaint_at = None;
            if let Some(w) = self.window.as_ref() {
                crate::perf::add(crate::perf::Metric::RequestEguiImmediate, 1);
                w.request_redraw();
            }
        } else {
            self.egui_repaint_at = egui_deadline(Instant::now(), delay);
        }

        // Find bar: buttons clicked this frame act on the tab that was
        // rendered; apply them before any tab switch so they can't land on
        // the wrong tab.
        if output.search.close {
            self.close_search();
        }
        if output.search.prev {
            self.step_search(false);
        }
        if output.search.next {
            self.step_search(true);
        }
        // The bar edited the query during this frame: re-match + reveal on
        // the next redraw (this frame's highlight was already shaped).
        if query_changed {
            if let Some(tab) = self.tabs.get_mut(active) {
                tab.search.query_changed();
            }
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
        }

        // Link hover feedback follows the grid under the pointer (content
        // may have scrolled or changed since the last mouse move).
        if self.hints_active() {
            self.update_link_cursor();
        }

        if let Some((pane_id, target)) = output.scroll_to
            && let Some(pane) = self.active_tab_mut().and_then(|tab| tab.pane_mut(pane_id))
            && pane.terminal.scroll_to_offset(target)
            && let Some(w) = self.window.as_ref()
        {
            w.request_redraw();
        }
        if let Some(i) = output.selected_tab.and_then(|id| self.tab_index(id)) {
            self.switch_tab(i);
        }
        if let Some(movement) = output.reordered_tab {
            self.reorder_tab(movement);
        }
        if output.new_tab {
            self.spawn_tab_for_window();
        }
        if output.toggle_bg_popover {
            self.tab_menu = None;
            self.tab_hover.dismiss(false);
            self.bg_popover_open = !self.bg_popover_open && self.background_count() > 0;
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
        }
        if let Some(id) = output.peek_tab {
            self.peek_background_tab(id);
        }
        if let Some(id) = output.park_tab {
            self.park_tab_for_window(id);
        }
        if let Some(id) = output.unpark_tab {
            self.unpark_tab(id);
        }
        if let Some(action) = output.confirm_action {
            match action {
                renderer::confirm_ui::ConfirmAction::Confirm => {
                    if self.confirm_pending_close() {
                        return true;
                    }
                }
                renderer::confirm_ui::ConfirmAction::Cancel => {
                    self.cancel_pending_close();
                }
            }
        }
        if let Some(id) = output.close_tab
            && self.request_close_tab(id)
        {
            return true;
        }
        if let Some(action) = output.tab_context_action {
            self.handle_tab_context_action(action);
        }
        // Update actions: manual check from Settings, or notice buttons
        // (install, dismiss, open the release page).
        if let Some(action) = output.update_action {
            self.on_update_action(action);
        }
        // "What's new": open a clicked link, close and record on request.
        self.after_whatsnew_frame();
        if self.tabs.is_empty() {
            return true;
        }
        // Settings overlay edited the live config during this frame:
        // route to the session and auto-save (GUI wins over external edits).
        // `config_before` is `None` when the panel was closed (no clone, no
        // mutation possible); `config_changed` was computed right after the
        // frame while the snapshot was still alive.
        if config_changed && let Some(before) = config_before.as_ref() {
            self.apply_settings_changes(before);
            self.save_config_from_settings();
        }
        self.sync_menu(false);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::egui_deadline;
    use std::time::{Duration, Instant};

    /// egui's `repaint_delay`: `MAX` must not schedule anything (idle stays
    /// reactive) and finite delays become absolute deadlines.
    #[test]
    fn egui_deadline_maps_delays_to_deadlines() {
        let now = Instant::now();
        assert_eq!(egui_deadline(now, Duration::MAX), None);
        assert_eq!(
            egui_deadline(now, Duration::from_millis(50)),
            Some(now + Duration::from_millis(50))
        );
        // Zero is normally handled as an immediate repaint by the caller,
        // but the mapping itself still degenerates to "now".
        assert_eq!(egui_deadline(now, Duration::ZERO), Some(now));
    }
}
