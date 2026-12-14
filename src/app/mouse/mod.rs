//! Mouse handling: drag-select, double-click word select, wheel scroll,
//! plus xterm mouse reporting (`1000/1002/1003/1006-SGR`).

mod hover;
mod press;
mod report;
mod selection;
mod wheel;

pub(crate) use hover::ChromeHover;
pub(crate) use report::{MotionState, ReportedMouse};
pub(crate) use selection::ClickState;
use selection::drag_selection;

use std::time::Instant;

use super::App;
use crate::selection::CellPos;

impl App {
    pub(crate) fn on_cursor_moved(&mut self, x: f32, y: f32) {
        self.cursor_pos = Some((x, y));
        if self.confirm_close.is_some() {
            self.set_link_cursor_icon(winit::window::CursorIcon::Default);
            self.update_chrome_hover(Some((x, y)));
            self.last_mouse_report = None;
            return;
        }
        // A held divider owns the pointer, including motion over the panes.
        if self.pane_drag.is_some() {
            self.drag_pane_divider(x, y);
            self.update_chrome_hover(Some((x, y)));
            self.update_link_cursor();
            self.last_mouse_report = None;
            return;
        }
        let strip_capture = self.tab_drag.captures_pointer();
        if strip_capture {
            let scale = self
                .renderer
                .as_ref()
                .map_or(1.0, |r| r.scale_factor().max(1.0));
            if let Some(id) = self.tab_drag.moved([x / scale, y / scale])
                && let Some(index) = self.tab_index(id)
            {
                self.switch_tab(index);
            }
        }
        self.update_chrome_hover(Some((x, y)));
        // Hovering a link (modifier held) or marked prompt gutter switches to
        // the pointer cursor; no frame is needed for links, and gutter hover
        // already requested a frame above on target transitions.
        self.update_link_cursor();
        // A tab-strip press owns the whole gesture, including motion over the
        // grid. Never turn its held primary button into a TUI drag/hover report.
        // Motion over an open tab context menu stays in chrome too.
        if strip_capture || self.cursor_over_tab_menu() {
            self.last_mouse_report = None;
            return;
        }
        // Mouse reporting: forward motion instead of extending a selection.
        let cell = self.cell_under_cursor();
        if self.route_mouse_motion_at(cell) {
            return;
        }
        let selecting = self.active_tab().is_some_and(|t| t.selecting);
        if !selecting {
            return;
        }
        let global = cell.and_then(|(_, row)| self.view_to_global(row));
        let (Some((col, _)), Some(g)) = (cell, global) else {
            return;
        };
        // Drag granularity comes from the press chain: chars follow the
        // cursor, words span whole matches, lines span whole rows.
        let (mode, anchor) = self
            .active_tab()
            .and_then(|t| t.select_anchor.map(|a| (t.select_mode, a)))
            .unwrap_or((crate::selection::SelectMode::Char, CellPos { x: col, y: g }));
        let (anchor, active) = {
            let Some(tab) = self.active_tab() else {
                return;
            };
            drag_selection(
                tab.terminal.grid(),
                mode,
                anchor,
                col,
                g,
                &self.config.selection,
            )
        };
        if let Some(tab) = self.active_tab_mut()
            && let Some(sel) = tab.selection.as_mut()
        {
            sel.anchor = anchor;
            sel.update(active);
            self.request_redraw();
        }
    }

    pub(crate) fn on_cursor_left(&mut self) {
        self.last_mouse_report = None;
        self.cursor_pos = None;
        self.tab_drag.pointer_gone();
        self.set_link_cursor_icon(winit::window::CursorIcon::Default);
        self.update_chrome_hover(None);
    }

    pub(crate) fn on_focused(&mut self, focused: bool) {
        self.focused = focused;
        // Unfocused windows draw a steady cursor; regained focus restarts the
        // blink, visible phase first, and its inactivity timeout. The redraw
        // below shows either change.
        let now = Instant::now();
        if focused {
            self.last_input = now;
            // The displayed tab is seen again; the redraw below shows it.
            self.tab_seen(self.active);
        }
        super::scheduling::blink_restart(now, &mut self.last_blink, &mut self.cursor_visible);
        if !focused {
            self.tab_drag.focus_lost();
            self.end_pane_drag();
            self.bg_popover_open = false;
            self.tab_menu = None;
            self.tab_hover.dismiss(false);
            self.last_mouse_report = None;
            self.mouse_pressed = 0;
            self.mouse_reported = None;
            self.link_press = false;
        }
        let report = self.active_tab().is_some_and(|t| t.terminal.focus_report());
        if report && let Some(tab) = self.active_tab() {
            tab.pty.write(if focused {
                b"\x1b[I".to_vec()
            } else {
                b"\x1b[O".to_vec()
            });
        }
        self.request_redraw();
        self.sync_menu(false);
    }
}

#[cfg(test)]
mod tests;
