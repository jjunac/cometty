//! Wheel scrolling and wheel reports.

use winit::event::MouseScrollDelta;

use crate::app::App;

impl App {
    /// Wheel input acts on the pane under the pointer, focused or not.
    pub(crate) fn on_wheel(&mut self, delta: MouseScrollDelta, egui_consumed: bool) {
        let (x, y) = self.cursor_pos.unwrap_or((-1.0, -1.0));
        self.with_pointer_target(x, y, |app| app.on_wheel_at_target(delta, egui_consumed));
    }

    /// Accumulate a pixel scroll delta into whole lines using the active
    /// renderer's line height (falling back to config when headless).
    pub(super) fn consume_pixel_wheel_lines(&mut self, dy: f64) -> isize {
        let fallback = f64::from(self.config.input.pixel_fallback_line_height).max(1.0);
        let line_height = self
            .renderer
            .as_ref()
            .map_or(fallback, |r| f64::from(r.line_height))
            .max(1.0);
        self.wheel_accum += dy / line_height;
        let lines = self.wheel_accum.trunc() as isize;
        if lines != 0 {
            self.wheel_accum -= lines as f64;
        }
        lines
    }

    /// Forward `lines` wheel ticks (positive = up, negative = down) to the
    /// active PTY using the active mouse-reporting encoding.
    pub(super) fn report_mouse_wheel_lines(
        &self,
        lines: isize,
        col: usize,
        view_row: usize,
        sgr: bool,
    ) {
        if lines == 0 {
            return;
        }
        let up = lines > 0;
        for _ in 0..lines.unsigned_abs() {
            let bytes = crate::input::encode_mouse_wheel(up, col, view_row, &self.modifiers, sgr);
            self.send_to_active_pty(bytes);
        }
    }

    pub(super) fn on_wheel_at_target(&mut self, delta: MouseScrollDelta, egui_consumed: bool) {
        if self.confirm_close.is_some() {
            return;
        }
        // Wheel over the tab context menu stays consumed; scrolling elsewhere
        // dismisses the menu so it never floats detached from a scrolled strip.
        if self.tab_menu.is_some() {
            if self.cursor_over_tab_menu() {
                return;
            }
            self.tab_menu = None;
            self.request_redraw();
        }
        // The horizontal strip consumes its own wheel/trackpad input. A held
        // strip gesture must not scroll/report to the terminal underneath it.
        if self.tab_drag.captures_pointer()
            || self.cursor_pos.is_some_and(|(_, y)| {
                self.renderer
                    .as_ref()
                    .is_some_and(|r| r.over_tab_bar(y, self.tabs.len()))
            })
        {
            self.dismiss_tab_hover(false);
            return;
        }
        // Scrolling over the open settings panel scrolls the panel.
        if self.settings.open && egui_consumed {
            return;
        }
        // The tray popover owns wheel input (its own scroll area), never
        // the terminal underneath it.
        if self.bg_popover_open
            && self.cursor_pos.is_some_and(|(x, y)| {
                self.renderer
                    .as_ref()
                    .is_some_and(|r| r.over_tab_popover(x, y))
            })
        {
            self.dismiss_tab_hover(false);
            return;
        }
        // Wheel over the find bar belongs to the bar (nothing scrollable
        // there), not to the terminal underneath it.
        if let Some((x, y)) = self.cursor_pos
            && self.press_on_search_bar(x, y)
        {
            return;
        }
        // Mouse reporting: forward wheel instead of scrolling locally.
        // `Shift` forces local scroll via `mouse_report_state`.
        if let Some((_, sgr)) = self.mouse_report_state() {
            let Some((col, view_row)) = self.cell_under_cursor() else {
                return;
            };
            let lines = match delta {
                MouseScrollDelta::LineDelta(_, y) => {
                    let n = y.round() as isize;
                    if n == 0 && y != 0.0 {
                        y.signum() as isize
                    } else {
                        n
                    }
                }
                MouseScrollDelta::PixelDelta(pos) => self.consume_pixel_wheel_lines(pos.y),
            };
            self.report_mouse_wheel_lines(lines, col, view_row, sgr);
            return;
        }
        let lines_per_tick = self.config.input.lines_per_tick;
        match delta {
            MouseScrollDelta::LineDelta(_, y) => {
                self.scroll_terminal((f64::from(y) * lines_per_tick).round() as isize);
            }
            MouseScrollDelta::PixelDelta(pos) => {
                let lines = self.consume_pixel_wheel_lines(pos.y);
                if lines != 0 {
                    self.scroll_terminal(lines);
                }
            }
        }
    }
}
