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
        // Preserve resize-before-feed ordering for visible frames.
        if self.drain_pty_before_frame() {
            return true;
        }
        if let Some(tab) = self.active_tab_mut() {
            let now = Instant::now();
            tab.sync.update(tab.terminal.in_sync(), now);
            if tab.sync.blocked(now) {
                // Every source of RedrawRequested observes synchronization,
                // including blink/chrome events. The explicit, bounded sync
                // deadline releases presentation even if the end is missing.
                crate::perf::add(crate::perf::Metric::Skipped, 1);
                return false;
            }
        }
        let frame_start = Instant::now();
        // Defensive: alt switches always drop the selection.
        if let Some(tab) = self.active_tab() {
            let alt_now = tab.terminal.grid().is_alt();
            if alt_now != tab.is_alt {
                self.clear_selection();
                if let Some(tab) = self.active_tab_mut() {
                    tab.is_alt = alt_now;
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

        let active = self.active;
        let Some((tab_id, version)) = self
            .tabs
            .get(active)
            .map(|t| (t.id, t.terminal.grid().version))
        else {
            return self.tabs.is_empty();
        };
        // Version-gated snapshot: idle blink frames reuse the last clone
        // instead of re-cloning `rows x cols` Cells every frame. A tab
        // switch changes `active`, so two tabs sharing a version still
        // rebuild (their content differs).
        if self.snapshot_tab != Some(tab_id) || self.snapshot_version != version {
            let _timing = crate::perf::measure(crate::perf::Metric::Snapshot);
            let rows = self.tabs[active].terminal.grid().view_rows();
            self.snapshot_rows.resize_with(rows.len(), Vec::new);
            self.snapshot_keys.truncate(rows.len());
            for (i, row) in rows.iter().enumerate() {
                let key = row.identity();
                if self.snapshot_tab == Some(tab_id) && self.snapshot_keys.get(i) == Some(&key) {
                    continue;
                }
                let dst = &mut self.snapshot_rows[i];
                row.copy_into(dst);
                crate::perf::add(crate::perf::Metric::SnapshotCells, row.len());
                if i < self.snapshot_keys.len() {
                    self.snapshot_keys[i] = key;
                } else {
                    self.snapshot_keys.push(key);
                }
            }
            self.snapshot_version = version;
            self.snapshot_tab = Some(tab_id);
        }

        // Small owned fields; the heavy `rows` stay in the cache above and
        // are borrowed for `render` (disjoint from the `&mut` borrows below).
        let (
            cursor,
            effective_cursor,
            cursor_shape,
            total,
            visible,
            offset,
            is_alt,
            selection_view,
        ) = match self.tabs.get(active) {
            Some(tab) => {
                let grid = tab.terminal.grid();
                let cursor = grid.cursor();
                let style = tab.terminal.cursor_style();
                // Steady cursors (DECSCUSR 2/4/6) ignore the blink phase;
                // blinking shapes follow `self.cursor_visible`.
                let effective_cursor = tab.terminal.cursor_visible()
                    && tab.terminal.scroll_offset() == 0
                    && (!style.blinking || self.cursor_visible);
                let total = grid.scrollback_len() + grid.rows();
                let selection_view = tab.selection.as_ref().and_then(|sel| {
                    crate::selection::selection_to_view(
                        sel,
                        grid.scrollback_len(),
                        grid.scroll_offset(),
                        grid.rows(),
                    )
                });
                (
                    cursor,
                    effective_cursor,
                    style.shape,
                    total,
                    grid.rows(),
                    tab.terminal.scroll_offset(),
                    grid.is_alt(),
                    selection_view,
                )
            }
            None => return self.tabs.is_empty(),
        };
        // Highlight snapshot for the find bar (owned, so the tab can be
        // borrowed mutably for the overlay below).
        let search_view = self.search_view();
        // Visible OSC 133 prompt exit-status indicators and gutter hover tooltip.
        let prompt_mode = self.prompt_indicator_mode();
        let prompt_marks = self
            .tabs
            .get(active)
            .map(|tab| tab.terminal.prompt_marks_view(prompt_mode))
            .filter(|view| !view.is_empty());
        let prompt_hover = match self.chrome_hover {
            super::mouse::ChromeHover::PromptGutter(view_row) => self
                .tabs
                .get(active)
                .and_then(|tab| tab.terminal.prompt_hover_at(view_row, prompt_mode)),
            _ => None,
        };
        // Keep the OS chrome in sync with the active tab's OSC title.
        self.sync_window_title();
        // Owned: the overlay borrows titles while also taking
        // `&mut` to the active tab's scrollbar. Parked tabs are listed by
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
        // Same idea for the find bar: the query field mutates `tab.search`
        // in place during the frame; a change re-matches on the next redraw.
        // Closed bars can't edit, so skip that `String` clone too.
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
            let rows = &self.snapshot_rows;
            let result = renderer.render(
                rows,
                renderer::CursorCtx {
                    pos: (cursor.x, cursor.y),
                    visible: effective_cursor,
                    shape: cursor_shape,
                    focused: self.focused,
                },
                version,
                renderer::HighlightCtx {
                    selection: selection_view,
                    search: search_view.as_deref(),
                    links: link_hints.as_ref(),
                    prompts: prompt_marks.as_ref(),
                },
                renderer::ScrollCtx {
                    window,
                    ui: &mut tab.scrollbar,
                    total,
                    visible,
                    offset,
                    is_alt,
                    tabs: &labels,
                    background_tabs: &background_labels,
                    active_tab: active_foreground,
                    peeking,
                    total_tabs,
                    bg_popover_open: self.bg_popover_open
                        && !self.settings.open
                        && !self.logs.open
                        && self.confirm_close.is_none(),
                    tab_menu,
                    tab_hover_card,
                    tab_drag: &mut self.tab_drag,
                    settings: &mut self.settings,
                    config: &mut self.config,
                    logs: &mut self.logs,
                    log_buffer: &self.log_buffer,
                    search: &mut tab.search,
                    input_notice: tab.input_notice.as_deref(),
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
            tab.visual_dirty = false;
            if let Some(t) = tab.last_output.take() {
                let elapsed = t.elapsed();
                crate::perf::tab_duration(tab.id, crate::perf::TabMetric::OutputPresent, elapsed);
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

        if let Some(target) = output.scroll_to
            && let Some(tab) = self.active_tab_mut()
            && tab.terminal.scroll_to_offset(target)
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
