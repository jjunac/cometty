//! Selection + chrome-hit-test helpers (viewed from `App`).

use super::App;
use crate::scrollbar;

/// Pure policy behind [`App::should_clear_selection`]: output clears the
/// selection unless a drag is in progress. Free function so it is
/// unit-testable without an `App` (which owns the window + renderer).
pub(crate) fn should_clear_selection_for(selecting: bool) -> bool {
    !selecting
}

impl App {
    /// Visible `(col, view_row)` under the last known cursor position.
    /// `None` on chrome (tab bar / scrollbar) or outside the grid.
    pub(crate) fn cell_under_cursor(&self) -> Option<(usize, usize)> {
        let (x, y) = self.cursor_pos?;
        let (rect, dims) = self.target_pane_geometry()?;
        self.renderer.as_ref()?.cell_in_pane(rect, dims, x, y)
    }

    /// Visible `(col, view_row)` clamped to the nearest grid edge, or `None`
    /// when the cursor position is unknown or the renderer is unavailable.
    pub(crate) fn clamped_cell_under_cursor(&self) -> Option<(usize, usize)> {
        let (x, y) = self.cursor_pos?;
        let (rect, dims) = self.target_pane_geometry()?;
        self.renderer
            .as_ref()?
            .cell_in_pane_clamped(rect, dims, x, y)
    }

    pub(crate) fn prompt_indicator_mode(&self) -> crate::prompt::PromptIndicatorMode {
        crate::prompt::PromptIndicatorMode::from_config(&self.config.terminal.prompt_indicators)
    }

    /// Visible view row under the cursor inside the left prompt gutter, if any.
    pub(crate) fn prompt_gutter_row_under_cursor(&self) -> Option<usize> {
        let (x, y) = self.cursor_pos?;
        let (rect, (_, rows)) = self.target_pane_geometry()?;
        self.renderer
            .as_ref()?
            .prompt_gutter_row_in(rect, rows, x, y)
    }

    /// Scroll the active tab up to the previous `OSC 133` prompt mark.
    pub(crate) fn jump_prev_prompt(&mut self) -> bool {
        let changed = self
            .active_tab_mut()
            .is_some_and(|t| t.terminal.jump_prev_prompt());
        if changed && let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
        changed
    }

    /// Scroll the active tab down to the next `OSC 133` prompt mark (or live bottom).
    pub(crate) fn jump_next_prompt(&mut self) -> bool {
        let changed = self
            .active_tab_mut()
            .is_some_and(|t| t.terminal.jump_next_prompt());
        if changed && let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
        changed
    }

    fn apply_output_selection(&mut self, range: crate::prompt::OutputRange) -> bool {
        let Some(tab) = self.active_tab_mut() else {
            return false;
        };
        tab.selecting = false;
        tab.select_mode = crate::selection::SelectMode::Char;
        tab.select_anchor = None;
        tab.selection = Some(range.into_selection());
        if let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
        true
    }

    /// Select the target `OSC 133` command's output (latest command at live
    /// bottom, or command covering viewport top while scrolled).
    pub(crate) fn select_command_output(&mut self) -> bool {
        let Some(range) = self
            .active_tab()
            .and_then(|t| t.terminal.target_command_output())
        else {
            return false;
        };
        self.apply_output_selection(range)
    }

    /// Select the `OSC 133` command output whose indicator sits on `view_row`.
    pub(crate) fn select_command_output_for_gutter_row(&mut self, view_row: usize) -> bool {
        let mode = self.prompt_indicator_mode();
        let Some(range) = self
            .active_tab()
            .and_then(|t| t.terminal.command_output_for_gutter_row(view_row, mode))
        else {
            return false;
        };
        self.apply_output_selection(range)
    }

    /// Select the `OSC 133` command output covering global row `global` (quad-click).
    pub(crate) fn select_command_output_at_global(&mut self, global: usize) -> bool {
        let Some(range) = self
            .active_tab()
            .and_then(|t| t.terminal.command_output_at_global(global))
        else {
            return false;
        };
        self.apply_output_selection(range)
    }

    /// Whether the overlay scrollbar is currently painted.
    pub(crate) fn scrollbar_visible(&self) -> bool {
        let Some(t) = self.active_tab() else {
            return false;
        };
        let grid = t.terminal.grid();
        !grid.is_alt()
            && scrollbar::geometry(
                100.0,
                grid.scrollback_len() + grid.rows(),
                grid.rows(),
                grid.scroll_offset(),
                &self.config.scrollbar,
            )
            .is_some()
    }

    /// True when the cursor is currently over the open tab context menu.
    pub(crate) fn cursor_over_tab_menu(&self) -> bool {
        self.tab_menu.is_some()
            && self.cursor_pos.is_some_and(|(x, y)| {
                self.renderer
                    .as_ref()
                    .is_some_and(|r| r.over_tab_menu(x, y))
            })
    }

    /// True when physical `x` is on scrollbar chrome (and it is visible).
    /// egui's `consumed` flag claims presses across the whole window, so
    /// selection must use this explicit hit-test instead.
    pub(crate) fn press_on_chrome(&self, x_phys: f32, y_phys: f32) -> bool {
        if self.tab_menu.is_some()
            && self
                .renderer
                .as_ref()
                .is_some_and(|r| r.over_tab_menu(x_phys, y_phys))
        {
            return true;
        }
        let tab_count = self.tabs.len();
        if self
            .renderer
            .as_ref()
            .is_some_and(|r| r.over_tab_bar(y_phys, tab_count))
        {
            return true;
        }
        // The find bar floats over the grid: a press on it must not start
        // a selection underneath.
        if self.press_on_search_bar(x_phys, y_phys) {
            return true;
        }
        if self.bg_popover_open
            && self
                .renderer
                .as_ref()
                .is_some_and(|r| r.over_tab_popover(x_phys, y_phys))
        {
            return true;
        }
        self.over_target_scrollbar(x_phys)
    }
    /// True when physical `x` is on the visible scrollbar of the pane pointer
    /// input targets.
    pub(crate) fn over_target_scrollbar(&self, x_phys: f32) -> bool {
        self.scrollbar_visible()
            && self.target_pane_geometry().is_some_and(|(rect, _)| {
                self.renderer
                    .as_ref()
                    .is_some_and(|r| r.over_scrollbar_in(rect, x_phys))
            })
    }

    pub(crate) fn view_to_global(&self, view_row: usize) -> Option<usize> {
        let t = self.active_tab()?;
        let grid = t.terminal.grid();
        Some(crate::selection::view_to_global(
            view_row,
            grid.scrollback_len(),
            grid.scroll_offset(),
        ))
    }

    #[allow(dead_code)] // Focused-pane convenience; per-pane paths use `Pane::clear_selection`.
    pub(crate) fn clear_selection(&mut self) {
        if let Some(tab) = self.active_tab_mut() {
            tab.clear_selection();
        }
    }

    /// Whether new PTY output may clear the active tab's selection.
    /// An in-progress drag (`selecting`) survives: clearing it mid-drag
    /// makes selecting under streaming output impossible. A completed
    /// selection still clears on the next burst.
    #[allow(dead_code)] // Per-pane drain uses `should_clear_selection_for` directly.
    pub(crate) fn should_clear_selection(&self) -> bool {
        should_clear_selection_for(self.active_tab().is_some_and(|t| t.selecting))
    }
}
