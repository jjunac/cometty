//! `App` tab lifecycle and management commands (spawn, duplicate, switch,
//! park/unpark/peek, reorder, close, attention, context menu actions).

use std::time::Instant;

use crate::procinfo;
use crate::pty::PtySession;
use crate::term::Terminal;

use super::super::{App, UserEvent};
use super::label::{
    TitleVars, bar_height_points, format_title, format_title_parts, next_tab_index, osc7_is_live,
    preferred_cwd, tab_is_seen, term_height_px, term_width_px, title_is_live, truncate_label,
    window_title_for,
};
use super::model::Tab;

impl App {
    pub(crate) fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub(crate) fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    /// Labels for the foreground tabs in order, for the tab-bar strip.
    pub(crate) fn tab_labels(&self) -> Vec<crate::tabbar::TabLabel> {
        self.tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.background)
            .map(|(i, t)| crate::tabbar::TabLabel {
                id: t.id,
                title: self.title_for_tab(i, t),
                status: t.status_summary(),
                glow: t.attention,
            })
            .collect()
    }

    /// Labels for the parked tabs, for the tray popover.
    pub(crate) fn background_labels(&self) -> Vec<crate::tabbar::BackgroundTabLabel> {
        self.tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| t.background)
            .map(|(i, t)| crate::tabbar::BackgroundTabLabel {
                id: t.id,
                title: self.title_for_tab(i, t),
                running: t.any_running(),
                attention: t.bg_attention,
                status: t.status_summary(),
                glow: t.attention,
            })
            .collect()
    }

    /// The user sees tab `index` (activated, peeked, unparked, or the
    /// window regained focus over it): its glow stops and its `OSC 7501`
    /// `done`/`error` results count as read. Returns whether chrome changed.
    pub(crate) fn tab_seen(&mut self, index: usize) -> bool {
        let Some(tab) = self.tabs.get_mut(index) else {
            return false;
        };
        let glowed = tab.attention.take().is_some();
        // Every pane's results are read once their tab is on screen; only the
        // focused pane's own marker clears, the others keep their outline
        // until focused (they are visible but not what the user is typing in).
        let mut acknowledged = false;
        for pane in &mut tab.panes {
            acknowledged |= pane.terminal.acknowledge_status();
        }
        let focus = tab.tree.focus();
        let marked = tab.pane(focus).is_some_and(|pane| pane.pane_attention);
        if marked {
            tab.pane_focused(focus);
        }
        acknowledged || glowed || marked
    }

    /// Route one tab's attention signal (bell, notification, OSC 7501
    /// transition) after a drain. A tab the user is looking at in a focused
    /// window has nothing to flag: its results are read on the spot. An
    /// unseen tab starts (or, after [`crate::tabbar::GLOW_REPULSE`],
    /// restarts) its glow. Returns whether chrome changed.
    #[cfg(test)]
    pub(crate) fn tab_wants_attention(&mut self, index: usize, now: Instant) -> bool {
        self.tab_wants_attention_from(index, None, now)
    }

    /// [`Self::tab_wants_attention`] for output from `pane` (when known): the
    /// pane gets its own outline unless it is the pane the user is typing in
    /// on a tab they are looking at.
    pub(crate) fn tab_wants_attention_from(
        &mut self,
        index: usize,
        pane: Option<u64>,
        now: Instant,
    ) -> bool {
        let seen = tab_is_seen(index, self.active, self.focused);
        let mut marked = false;
        if let Some(id) = pane
            && let Some(tab) = self.tabs.get_mut(index)
        {
            let watched = seen && tab.tree.focus() == id;
            if !watched
                && let Some(p) = tab.pane_mut(id)
                && !p.pane_attention
            {
                p.pane_attention = true;
                marked = true;
            }
        }
        let tab_changed = self.tab_wants_attention_inner(index, now);
        marked || tab_changed
    }

    fn tab_wants_attention_inner(&mut self, index: usize, now: Instant) -> bool {
        if tab_is_seen(index, self.active, self.focused) {
            return self.tab_seen(index);
        }
        let mode = crate::tabbar::AttentionMode::from_config(&self.config.tabbar.attention);
        let Some(tab) = self.tabs.get_mut(index) else {
            return false;
        };
        if mode == crate::tabbar::AttentionMode::Off {
            return false;
        }
        match tab.attention {
            Some(started)
                if now.saturating_duration_since(started) < crate::tabbar::GLOW_REPULSE =>
            {
                false
            }
            _ => {
                tab.attention = Some(now);
                true
            }
        }
    }

    /// Foreground tabs occupy a prefix of `App::tabs`, so strip indices,
    /// `Cmd+1..9`, and `Ctrl+Tab` need no translation.
    pub(crate) fn foreground_count(&self) -> usize {
        self.tabs.iter().take_while(|tab| !tab.background).count()
    }

    pub(crate) fn background_count(&self) -> usize {
        self.tabs.len() - self.foreground_count()
    }

    pub(crate) fn is_peeking(&self) -> bool {
        self.active_tab().is_some_and(|tab| tab.background)
    }

    /// Foreground index to return to when leaving a peek: the last viewed
    /// foreground tab, else the first one.
    pub(crate) fn focus_foreground_index(&self) -> usize {
        let fg = self.foreground_count();
        if fg == 0 {
            return 0;
        }
        self.last_foreground_tab
            .and_then(|id| self.tab_index(id))
            .filter(|&index| index < fg)
            .unwrap_or(0)
    }

    pub(crate) fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    /// Commit one drop, moving the entire tab (including its transport and
    /// caches). A positional change is not a content switch or a grid resize.
    /// Only foreground tabs participate in the strip.
    pub(crate) fn reorder_tab(&mut self, movement: crate::tabbar::TabMove) -> bool {
        let foreground = self.foreground_count();
        let Some(from) = self.tab_index(movement.id).filter(|&i| i < foreground) else {
            return false;
        };
        let to = movement.to;
        if to >= foreground || from == to {
            return false;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = crate::tabbar::index_after_move(self.active, from, to);
        self.pty_schedule.moved(from, to);
        self.tab_menu = None;
        self.tab_hover.dismiss(false);
        self.session_changed();
        self.request_redraw();
        true
    }

    /// Move foreground tab `id` by `delta` slots (`-1` left, `+1` right).
    /// No-op at the strip boundary or for parked/missing tabs.
    pub(crate) fn move_tab_by(&mut self, id: u64, delta: isize) -> bool {
        let foreground = self.foreground_count();
        let Some(from) = self.tab_index(id).filter(|&i| i < foreground) else {
            return false;
        };
        let Some(to) = from.checked_add_signed(delta).filter(|&i| i < foreground) else {
            return false;
        };
        self.reorder_tab(crate::tabbar::TabMove { id, to })
    }

    /// Resolved per-frame view for the open tab context menu, or `None` when
    /// closed, behind settings/confirm modal, on a hidden bar, or targeting a
    /// non-foreground tab.
    pub(crate) fn tab_context_menu_view(&self) -> Option<crate::tabbar::TabContextMenuView> {
        if self.settings.open
            || self.confirm_close.is_some()
            || bar_height_points(self.tabs.len(), &self.config.tabbar) <= 0.0
        {
            return None;
        }
        let menu = self.tab_menu?;
        let foreground = self.foreground_count();
        let index = self.tab_index(menu.tab_id).filter(|&i| i < foreground)?;
        let tab = &self.tabs[index];
        let is_active = index == self.active;
        Some(crate::tabbar::TabContextMenuView {
            tab_id: menu.tab_id,
            pos: menu.pos,
            can_move_left: index > 0,
            can_move_right: index + 1 < foreground,
            has_path: tab.current_cwd().is_some(),
            can_split_right: self.can_split_tab(index, crate::panes::Axis::Columns),
            can_split_down: self.can_split_tab(index, crate::panes::Axis::Rows),
            can_close_others: foreground > 1,
            can_close_right: index + 1 < foreground,
            park_shortcut: is_active
                .then(|| crate::tabbar::park_shortcut_label(&self.config.input))
                .flatten(),
        })
    }

    /// Drop the tab context menu if its target vanished/parked or the tab bar
    /// is no longer visible.
    pub(crate) fn reconcile_tab_menu(&mut self) {
        let Some(menu) = self.tab_menu else {
            return;
        };
        let foreground = self.foreground_count();
        let valid = bar_height_points(self.tabs.len(), &self.config.tabbar) > 0.0
            && self.tab_index(menu.tab_id).is_some_and(|i| i < foreground);
        if !valid {
            self.tab_menu = None;
        }
    }

    /// Only foreground tab bodies can start a reorder, and only when the
    /// strip has a second foreground tab. Parked tabs do not make a lone
    /// foreground tab draggable: cancelling that source would swallow its click.
    pub(crate) fn can_drag_tab(&self, id: u64) -> bool {
        let foreground = self.foreground_count();
        foreground > 1 && self.tab_index(id).is_some_and(|i| i < foreground)
    }

    pub(crate) fn reconcile_tab_drag(&mut self) {
        let valid = self
            .tab_drag
            .source()
            .is_some_and(|id| self.can_drag_tab(id));
        self.tab_drag.retain_source(valid);
    }

    fn resolved_title_for_tab(&self, i: usize, t: &Tab, truncate: bool) -> String {
        // Shell-reported OSC 7 (only while it is live for the
        // current job) or the shell process's kernel cwd, picked by
        // who owns the terminal (see `preferred_cwd`); shortened at
        // the last moment so the cache keeps raw paths.
        let shell_foreground = t
            .pty
            .shell_pid()
            .is_some_and(|pid| t.foreground.pgid == Some(pid));
        let osc7_live = osc7_is_live(
            t.terminal.cwd_version(),
            t.foreground.cwd_baseline,
            shell_foreground,
        );
        let cwd = preferred_cwd(
            t.terminal.cwd().filter(|_| osc7_live),
            t.foreground.cwd.as_deref(),
            shell_foreground,
        )
        .map(procinfo::shorten_home);
        // `running` (not `!shell_foreground`): with no known foreground
        // group nothing is a job, so a title can never stick.
        if self.config.tabbar.live_title
            && title_is_live(
                t.terminal.title_version(),
                t.foreground.title_baseline,
                !t.running,
                t.terminal.title().trim(),
            )
        {
            let trimmed = t.terminal.title().trim();
            return if truncate {
                truncate_label(trimmed, self.config.tabbar.max_label_chars)
            } else {
                trimmed.to_string()
            };
        }
        let vars = TitleVars {
            title: t.terminal.title(),
            command: t.foreground.command.as_deref(),
            cwd: cwd.as_deref(),
            tab: i,
        };
        if truncate {
            format_title(&vars, &self.config.tabbar)
        } else {
            format_title_parts(&vars, &self.config.tabbar).0
        }
    }

    /// Full untruncated tab title (for the hover card).
    pub(crate) fn full_title_for_tab(&self, i: usize, t: &Tab) -> String {
        self.resolved_title_for_tab(i, t, false)
    }

    pub(crate) fn title_for_tab(&self, i: usize, t: &Tab) -> String {
        self.resolved_title_for_tab(i, t, true)
    }

    /// Push the active tab's OSC title to the OS window chrome.
    /// No-op when unchanged or when the window isn't ready yet.
    pub(crate) fn sync_window_title(&mut self) {
        let desired = self
            .active_tab()
            .map(|t| window_title_for(t.terminal.title(), &self.config).to_string())
            .unwrap_or_else(|| self.config.window.title.clone());
        if desired == self.window_title {
            return;
        }
        self.window_title = desired.clone();
        if let Some(w) = self.window.as_ref() {
            w.set_title(&desired);
        }
    }

    pub(crate) fn waker(&self) -> impl Fn() + Send + Sync + 'static {
        let proxy = self.proxy.clone();
        move || {
            if let Some(p) = proxy.as_ref() {
                let _ = p.send_event(UserEvent::PtyAvailable);
            }
        }
    }

    /// Resize every tab to fit the current window and tab count.
    /// Required when the bar appears/disappears (1 <-> 2 tabs): the grid
    /// gains or loses tab-bar height of vertical space.
    pub(crate) fn sync_tab_sizes(&mut self) {
        let (w, h, scale, cell_w, line_h) = match (self.window.as_ref(), self.renderer.as_ref()) {
            (Some(w), Some(r)) => {
                let s = w.inner_size();
                (
                    s.width.max(1),
                    s.height.max(1),
                    r.scale_factor(),
                    r.cell_width,
                    r.line_height,
                )
            }
            _ => return,
        };
        let geo = super::super::panes::PaneGeometry::new(
            (w, h),
            scale,
            self.tabs.len(),
            (cell_w, line_h),
            (
                &self.config.tabbar,
                &self.config.terminal,
                &self.config.panes,
            ),
        );
        let mut changed = false;
        for tab in &mut self.tabs {
            changed |= tab.apply_layout(&geo);
        }
        if changed {
            if let Some(r) = self.renderer.as_mut() {
                r.invalidate();
            }
            self.request_redraw();
        }
    }

    /// Spawn a tab at `cols`x`rows` and switch to it; `cwd` (a restored
    /// tab's directory) overrides `[shell] cwd`. Returns false when the PTY
    /// failed to spawn (error already logged).
    pub(crate) fn spawn_tab(&mut self, cols: usize, rows: usize, cwd: Option<&str>) -> bool {
        self.spawn_tab_at(cols, rows, cwd, None)
    }

    fn spawn_tab_at(
        &mut self,
        cols: usize,
        rows: usize,
        cwd: Option<&str>,
        insert_at: Option<usize>,
    ) -> bool {
        let terminal = Terminal::new_with_config(cols, rows, self.theme, &self.config);
        let pty = match PtySession::spawn_with_size(cols, rows, self.waker(), &self.config, cwd) {
            Ok(p) => p,
            Err(e) => {
                log::error!("failed to spawn pty: {e:#}");
                return false;
            }
        };
        // The label stays `Tab N` until the first prompt output triggers
        // `refresh_title`: a spawn-time query would race the child's exec
        // and may report cometty's own image as `$command`.
        let id = self.next_tab_id;
        self.next_tab_id = self.next_tab_id.wrapping_add(1);
        if let Some(old) = self.active_tab_mut() {
            old.last_output = None;
            old.last_key_write = None;
        }
        let mut tab = Tab::new(id, terminal, pty);
        tab.spawn_cwd = cwd.map(str::to_string);
        self.cancel_tab_drag();
        self.bg_popover_open = false;
        self.tab_menu = None;
        self.tab_hover.dismiss(false);
        // New foreground tabs stay inside the foreground prefix so parked tabs
        // remain contiguous behind it.
        let foreground = self.foreground_count();
        let insert = insert_at.map_or(foreground, |pos| pos.min(foreground));
        self.tabs.insert(insert, tab);
        self.pty_schedule.inserted(insert);
        self.active = insert;
        self.mouse_reported = None;
        self.last_mouse_report = None;
        self.last_foreground_tab = Some(id);
        self.spawned_any = true;
        self.session_changed();
        log::debug!("spawned tab {} ({}x{})", self.tabs.len(), cols, rows);
        if let Some(r) = self.renderer.as_mut() {
            r.invalidate();
        }
        self.request_redraw();
        // Showing the bar for the 2nd tab steals vertical space from all
        // grids; keep every tab the same size.
        self.sync_tab_sizes();
        true
    }

    /// Spawn a tab sized for the current window, for `Ctrl+T` / `Cmd+T`.
    /// Returns false when the window/renderer is not ready or the PTY
    /// failed to spawn.
    pub(crate) fn spawn_tab_for_window(&mut self) -> bool {
        self.spawn_tab_for_window_at(None)
    }

    /// [`Self::spawn_tab_for_window`] with a cwd for the new shell (parking
    /// the only foreground tab leaves its replacement in the same place).
    fn spawn_tab_for_window_at(&mut self, cwd: Option<&str>) -> bool {
        self.spawn_tab_for_window_at_index(cwd, None)
    }

    fn spawn_tab_for_window_at_index(
        &mut self,
        cwd: Option<&str>,
        insert_at: Option<usize>,
    ) -> bool {
        let Some(renderer) = self.renderer.as_ref() else {
            return false;
        };
        let Some(window) = self.window.as_ref() else {
            return false;
        };
        let size = window.inner_size();
        let w = term_width_px(
            size.width.max(1),
            renderer.scale_factor(),
            &self.config.terminal,
        );
        // The new tab makes `len + 1` tabs, which decides whether the bar
        // (and its height) is visible.
        let future = self.tabs.len() + 1;
        let h = term_height_px(
            size.height.max(1),
            renderer.scale_factor(),
            future,
            &self.config.tabbar,
        );
        let (cols, rows) = super::super::compute_grid_size(
            w,
            h,
            renderer.cell_width,
            renderer.line_height,
            &self.config.terminal,
        );
        self.spawn_tab_at(cols, rows, cwd, insert_at)
    }

    /// Resolve a local working directory for duplicating foreground tab `id`.
    /// Prefers a live local OSC 7 directory, falls back to the shell's kernel
    /// cwd, and drops directories that no longer exist on disk so spawning
    /// falls back cleanly to `[shell] cwd`.
    pub(crate) fn duplicate_cwd_for(&self, id: u64) -> Option<String> {
        let foreground = self.foreground_count();
        let index = self.tab_index(id).filter(|&i| i < foreground)?;
        let tab = &self.tabs[index];
        tab.local_cwd(self.local_host.as_deref())
            .or_else(|| tab.shell_cwd())
            .filter(|dir| std::path::Path::new(dir).is_dir())
            .map(str::to_string)
    }

    /// Open a new foreground tab immediately to the right of `id` in its
    /// working directory.
    pub(crate) fn duplicate_tab(&mut self, id: u64) -> bool {
        let foreground = self.foreground_count();
        let Some(index) = self.tab_index(id).filter(|&i| i < foreground) else {
            return false;
        };
        let cwd = self.duplicate_cwd_for(id);
        self.spawn_tab_for_window_at_index(cwd.as_deref(), Some(index + 1))
    }

    /// Copy tab `id`'s current working directory to the system clipboard.
    pub(crate) fn copy_tab_path(&mut self, id: u64) -> bool {
        let Some(path) = self
            .tab_index(id)
            .and_then(|i| self.tabs[i].current_cwd().map(str::to_string))
        else {
            return false;
        };
        self.set_clipboard_text(&path)
    }

    /// Close all foreground tabs other than `id` directly (unguarded).
    /// User-initiated closes route through [`Self::request_close_other_tabs`].
    #[allow(dead_code)]
    pub(crate) fn close_other_tabs(&mut self, id: u64) -> bool {
        let foreground = self.foreground_count();
        let Some(target) = self.tab_index(id).filter(|&i| i < foreground) else {
            return false;
        };
        let removed: Vec<usize> = (0..foreground).filter(|&i| i != target).collect();
        self.close_foreground_tabs(id, removed)
    }

    /// Close foreground tabs to the right of `id` directly (unguarded).
    /// User-initiated closes route through [`Self::request_close_tabs_to_right`].
    #[allow(dead_code)]
    pub(crate) fn close_tabs_to_right(&mut self, id: u64) -> bool {
        let foreground = self.foreground_count();
        let Some(target) = self.tab_index(id).filter(|&i| i < foreground) else {
            return false;
        };
        let removed: Vec<usize> = ((target + 1)..foreground).collect();
        self.close_foreground_tabs(id, removed)
    }

    pub(crate) fn close_foreground_tabs(&mut self, keep_id: u64, removed: Vec<usize>) -> bool {
        if removed.is_empty() {
            return false;
        }
        log::debug!(
            "closing {} foreground tab(s) ({} left)",
            removed.len(),
            self.tabs.len() - removed.len()
        );
        let active_before = self.tabs.get(self.active).map(|tab| tab.id);
        let was_peeking = self.is_peeking();
        for &index in removed.iter().rev() {
            self.tabs.remove(index);
        }
        self.pty_schedule.removed(&removed, self.tabs.len());
        self.reconcile_tab_drag();
        self.reconcile_tab_hover();
        self.session_changed();
        // Keep the surviving active tab (including a background peek); when the
        // active tab was among the closed ones, focus the tab acted on.
        let fallback_slot = self.tab_index(keep_id).unwrap_or(0);
        self.reconcile_removed_tabs(active_before, was_peeking, fallback_slot);
        let active_after = self.tabs.get(self.active).map(|tab| tab.id);
        if active_after != active_before {
            self.mouse_reported = None;
            self.last_mouse_report = None;
            if let Some(tab) = self.active_tab_mut() {
                tab.search.invalidate();
            }
            self.sync_window_title();
        }
        if let Some(r) = self.renderer.as_mut() {
            r.invalidate();
        }
        self.request_redraw();
        self.sync_tab_sizes();
        true
    }

    /// Apply an action chosen from the tab right-click context menu.
    pub(crate) fn handle_tab_context_action(&mut self, action: crate::tabbar::TabContextAction) {
        self.tab_menu = None;
        match action {
            crate::tabbar::TabContextAction::Duplicate(id) => {
                self.duplicate_tab(id);
            }
            crate::tabbar::TabContextAction::SplitRight(id) => {
                self.split_tab_by_id(id, crate::panes::Axis::Columns);
            }
            crate::tabbar::TabContextAction::SplitDown(id) => {
                self.split_tab_by_id(id, crate::panes::Axis::Rows);
            }
            crate::tabbar::TabContextAction::Park(id) => {
                self.park_tab_for_window(id);
            }
            crate::tabbar::TabContextAction::MoveLeft(id) => {
                self.move_tab_by(id, -1);
            }
            crate::tabbar::TabContextAction::MoveRight(id) => {
                self.move_tab_by(id, 1);
            }
            crate::tabbar::TabContextAction::CopyPath(id) => {
                self.copy_tab_path(id);
            }
            crate::tabbar::TabContextAction::Close(id) => {
                self.request_close_tab(id);
            }
            crate::tabbar::TabContextAction::CloseOthers(id) => {
                self.request_close_other_tabs(id);
            }
            crate::tabbar::TabContextAction::CloseToRight(id) => {
                self.request_close_tabs_to_right(id);
            }
        }
        if !self.tabs.is_empty() {
            self.request_redraw();
        }
    }

    /// Switch to tab `index`. No-op when out of range.
    ///
    /// A foreground index shows that tab and records it as the return point
    /// for a later peek. A background index is an in-place peek: the main
    /// strip keeps its foreground tabs without an inner active pill.
    pub(crate) fn switch_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if index == self.active {
            if self.bg_popover_open || self.tab_menu.is_some() {
                self.bg_popover_open = false;
                self.tab_menu = None;
                self.request_redraw();
            }
            return;
        }
        if self
            .tab_drag
            .source()
            .is_some_and(|id| self.tabs[index].id != id)
        {
            self.cancel_tab_drag();
        }
        if let Some(old) = self.active_tab_mut() {
            old.last_output = None;
            old.last_key_write = None;
        }
        self.active = index;
        self.mouse_reported = None;
        self.last_mouse_report = None;
        // The frame below repaints the strip either way.
        self.tab_seen(index);
        let id = self.tabs[index].id;
        if self.tabs[index].background {
            // Seeing the tab clears its "job finished" marker.
            self.tabs[index].bg_attention = false;
            self.last_background_tab = Some(id);
        } else {
            self.last_foreground_tab = Some(id);
        }
        self.bg_popover_open = false;
        self.tab_menu = None;
        self.tab_hover.dismiss(false);
        self.session_changed();
        log::debug!("switched to tab {index}");
        // Two tabs can share a grid version while holding different
        // content: the new tab's cached matches must be recomputed.
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.search.invalidate();
        }
        if let Some(r) = self.renderer.as_mut() {
            r.invalidate();
        }
        self.sync_window_title();
        self.request_redraw();
    }

    /// Switch directly to foreground tab `index` (`Cmd+1..9` / `Super+1..9`).
    /// Indices past the foreground prefix are no-ops so direct-tab shortcuts
    /// never jump into parked background tabs, and hitting a foreground slot
    /// while peeking exits the peek.
    pub(crate) fn switch_foreground_tab(&mut self, index: usize) {
        if index < self.foreground_count() {
            self.switch_tab(index);
        }
    }

    /// Cycle foreground tabs by `delta` with wrap-around (`+1` next, `-1`
    /// prev). A peek exits to the last foreground tab first, so the main
    /// strip keeps its usual cycle.
    pub(crate) fn switch_relative(&mut self, delta: isize) {
        let foreground = self.foreground_count();
        let current = if self.is_peeking() {
            self.focus_foreground_index()
        } else {
            self.active
        };
        if foreground >= 2 {
            let next = next_tab_index(current, foreground, delta);
            self.switch_tab(next);
        } else if self.is_peeking() {
            self.switch_tab(current);
        }
    }

    /// Park the active foreground tab in the background tray, or unpark it
    /// when the view is a peek.
    pub(crate) fn toggle_background_tab(&mut self) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let id = tab.id;
        if tab.background {
            self.unpark_tab(id);
        } else {
            self.park_tab_for_window(id);
        }
    }

    /// Park the requested foreground tab, shared by the strip button and
    /// shortcut. Parking the last one first needs a replacement prompt.
    pub(crate) fn park_tab_for_window(&mut self, id: u64) {
        let Some(index) = self.tab_index(id) else {
            return;
        };
        let tab = &self.tabs[index];
        if tab.background {
            return;
        }
        if self.foreground_count() > 1 {
            self.park_tab(id);
            return;
        }
        // Parking the only main tab would leave no foreground tab. Spawn a
        // fresh prompt in the same directory first, then park the old tab.
        let cwd = tab.shell_cwd().map(str::to_string);
        let displayed = self
            .active_tab()
            .map(|tab| tab.id)
            .filter(|&active| active != id);
        if self.spawn_tab_for_window_at(cwd.as_deref()) {
            // A button on the lone foreground tab may be clicked during a
            // background peek. Keep displaying that other terminal.
            if let Some(index) = displayed.and_then(|id| self.tab_index(id)) {
                self.switch_tab(index);
            }
            self.park_tab(id);
        }
    }

    /// Toggle an in-place peek at the most recent background tab, returning
    /// to the last foreground tab when already peeking.
    pub(crate) fn toggle_peek_background(&mut self) {
        if self.is_peeking() {
            self.switch_tab(self.focus_foreground_index());
            return;
        }
        if let Some(index) = self.pick_background_index() {
            self.switch_tab(index);
        }
    }

    fn pick_background_index(&self) -> Option<usize> {
        let foreground = self.foreground_count();
        if foreground >= self.tabs.len() {
            return None;
        }
        self.last_background_tab
            .and_then(|id| self.tab_index(id))
            .filter(|&index| self.tabs[index].background)
            .or_else(|| {
                (foreground..self.tabs.len())
                    .rev()
                    .find(|&i| self.tabs[i].background)
            })
    }

    /// Show a parked tab in place, without moving it back to the strip.
    pub(crate) fn peek_background_tab(&mut self, id: u64) {
        if let Some(index) = self
            .tab_index(id)
            .filter(|&index| self.tabs[index].background)
        {
            self.switch_tab(index);
        }
    }

    /// Move one foreground tab behind the strip. No-op for a background tab
    /// or the last foreground tab (callers spawn a replacement first).
    pub(crate) fn park_tab(&mut self, id: u64) {
        let Some(from) = self.tab_index(id) else {
            return;
        };
        if self.tabs[from].background || self.foreground_count() <= 1 {
            return;
        }
        let was_active = from == self.active;
        let target = if was_active {
            let fallback = self.focus_foreground_index();
            if fallback != from {
                fallback
            } else if from > 0 {
                // `last_foreground_tab` is normally the active tab itself;
                // park to its previous neighbour, or the next for tab 0.
                from - 1
            } else {
                1
            }
        } else {
            self.active
        };
        let mut tab = self.tabs.remove(from);
        tab.background = true;
        tab.bg_attention = false;
        self.tabs.push(tab);
        self.active = if target > from { target - 1 } else { target };
        self.pty_schedule.moved(from, self.tabs.len() - 1);
        self.last_background_tab = Some(id);
        if let Some(tab) = self.tabs.get(self.active)
            && !tab.background
        {
            self.last_foreground_tab = Some(tab.id);
        }
        if was_active {
            self.mouse_reported = None;
            self.last_mouse_report = None;
            if self.focused {
                self.tab_seen(self.active);
            }
            self.sync_window_title();
        }
        self.reconcile_tab_drag();
        self.tab_menu = None;
        self.tab_hover.dismiss(false);
        self.session_changed();
        log::debug!("parked tab {id} ({} background)", self.background_count());
        if let Some(r) = self.renderer.as_mut() {
            r.invalidate();
        }
        self.request_redraw();
        self.sync_tab_sizes();
    }

    /// Bring a parked tab back to the end of the main strip and show it.
    pub(crate) fn unpark_tab(&mut self, id: u64) {
        let Some(from) = self.tab_index(id) else {
            return;
        };
        if !self.tabs[from].background {
            return;
        }
        let mut tab = self.tabs.remove(from);
        tab.background = false;
        tab.bg_attention = false;
        let insert = self.foreground_count();
        self.tabs.insert(insert, tab);
        self.active = insert;
        self.tab_seen(insert);
        self.last_foreground_tab = Some(id);
        self.bg_popover_open = false;
        self.tab_menu = None;
        self.tab_hover.dismiss(false);
        self.pty_schedule.moved(from, insert);
        if self.background_count() == 0 {
            self.last_background_tab = None;
        }
        self.session_changed();
        log::debug!("unparked tab {id}");
        if let Some(r) = self.renderer.as_mut() {
            r.invalidate();
        }
        self.request_redraw();
        self.sync_tab_sizes();
    }

    /// Close the currently displayed tab directly (unguarded). User-initiated
    /// closes route through [`Self::request_close_active_tab`]. Returns true
    /// when no tabs remain and the caller should exit the event loop.
    #[allow(dead_code)]
    pub(crate) fn close_active_tab(&mut self) -> bool {
        self.bg_popover_open = false;
        self.tab_menu = None;
        self.close_tab(self.active)
    }

    /// Close tab `index`. Returns true when no tabs remain and the
    /// caller should exit the event loop.
    pub(crate) fn close_tab(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return self.tabs.is_empty();
        }
        log::debug!("closed tab {index} ({} left)", self.tabs.len() - 1);
        let active_id = (index != self.active).then(|| self.tabs[self.active].id);
        let was_peeking = self.is_peeking();
        self.tabs.remove(index);
        self.pty_schedule.removed(&[index], self.tabs.len());
        self.reconcile_tab_drag();
        self.reconcile_tab_menu();
        self.reconcile_tab_hover();
        self.session_changed();
        if self.tabs.is_empty() {
            return true;
        }
        self.reconcile_removed_tabs(active_id, was_peeking, index);
        if let Some(r) = self.renderer.as_mut() {
            r.invalidate();
        }
        self.sync_window_title();
        self.request_redraw();
        // Closing down to 1 tab hides the bar and hands the space back.
        self.sync_tab_sizes();
        false
    }

    /// Restore active/focus bookkeeping after removals. Keeps the surviving
    /// displayed tab by identity (a peek stays a peek), returns to the last
    /// foreground tab when a peeked tab goes away, keeps foreground closes
    /// inside the main strip, and promotes a parked tab when the last
    /// foreground tab disappeared so the window never becomes all-background.
    pub(crate) fn reconcile_removed_tabs(
        &mut self,
        active_before: Option<u64>,
        was_peeking: bool,
        slot: usize,
    ) {
        if self.tabs.is_empty() {
            return;
        }
        self.active = match active_before.and_then(|id| self.tab_index(id)) {
            Some(index) => index,
            None => {
                let foreground = self.foreground_count();
                if was_peeking || foreground == 0 {
                    self.focus_foreground_index()
                } else {
                    slot.min(foreground - 1)
                }
            }
        };
        if self.foreground_count() == 0 {
            let promote = self
                .tabs
                .get(self.active)
                .filter(|tab| tab.background)
                .map(|_| self.active)
                .unwrap_or(self.tabs.len() - 1);
            let mut tab = self.tabs.remove(promote);
            tab.background = false;
            tab.bg_attention = false;
            self.tabs.insert(0, tab);
            self.pty_schedule.moved(promote, 0);
            self.active = 0;
        }
        // Whatever is displayed now is seen if the window has focus; the
        // callers repaint after reconciling.
        if self.focused {
            self.tab_seen(self.active);
        }
        let (id, background) = self
            .tabs
            .get(self.active)
            .map(|tab| (tab.id, tab.background))
            .unwrap_or((0, false));
        if background {
            self.last_background_tab = Some(id);
        } else {
            self.last_foreground_tab = Some(id);
        }
        if self
            .last_foreground_tab
            .and_then(|id| self.tab_index(id))
            .is_none_or(|index| self.tabs[index].background)
        {
            self.last_foreground_tab = self
                .tabs
                .iter()
                .find(|tab| !tab.background)
                .map(|tab| tab.id);
        }
        if self
            .last_background_tab
            .and_then(|id| self.tab_index(id))
            .is_none_or(|index| !self.tabs[index].background)
        {
            self.last_background_tab = self
                .tabs
                .iter()
                .rev()
                .find(|tab| tab.background)
                .map(|tab| tab.id);
        }
        if self.background_count() == 0 {
            self.bg_popover_open = false;
        }
        self.reconcile_tab_menu();
    }
}
