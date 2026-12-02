//! Mouse handling: drag-select, double-click word select, wheel scroll,
//! plus xterm mouse reporting (`1000/1002/1003/1006-SGR`).

use std::time::Instant;

use winit::event::{ElementState, MouseButton, MouseScrollDelta};

use super::App;
use crate::grid::MouseMode;
use crate::selection::{CellPos, Selection};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MotionState {
    tab: u64,
    cell: (usize, usize),
    button: Option<u8>,
    modifiers: winit::keyboard::ModifiersState,
    mode: MouseMode,
    sgr: bool,
}

/// PTY-reported mouse buttons currently held on a specific tab, plus the last
/// grid cell reported for them (fallback when the release lands outside the
/// grid).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReportedMouse {
    tab: u64,
    buttons: u8,
    last_cell: (usize, usize),
}

#[derive(Clone, Copy, Debug, Default)]
struct PointerHit {
    notice: Option<crate::renderer::update_ui::NoticeTarget>,
    cell: Option<(usize, usize)>,
    clamped_cell: Option<(usize, usize)>,
    gutter_row: Option<usize>,
}

/// What the pointer is over in egui chrome, judged from the last painted
/// frame. Only these can change appearance under a moving pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ChromeHover {
    /// The terminal grid, empty strip space, a faded scrollbar strip, or
    /// outside the window: nothing there paints hover.
    #[default]
    None,
    /// A tab, its close `×` / park `↓`, the `+` button, or the background tray.
    Strip(crate::tabbar::StripTarget),
    /// The visible scrollbar track (highlighted while hovered).
    Scrollbar,
    /// The find bar: a text field and buttons with their own hover states.
    SearchBar,
    /// The background-tab tray popover: clickable rows/buttons.
    Popover,
    /// The tab right-click context menu: clickable action rows.
    TabMenu,
    /// An open settings or log panel, including its popups and tooltips.
    Panel,
    /// The update notice: its body or one of its buttons (hover-tinted).
    UpdateNotice(crate::renderer::update_ui::NoticeTarget),
    /// The close-confirmation modal: its backdrop, card, scrollable list, or buttons.
    ConfirmClose(crate::renderer::confirm_ui::ConfirmTarget),
    /// A marked `OSC 133` prompt row in the left exit-status gutter.
    PromptGutter(usize),
    /// The draggable divider between two panes (resize cursor).
    Divider(crate::panes::Axis),
}

/// Pointer motion (`CursorMoved`/`CursorLeft`) repaints only when chrome under
/// it can look different: during native strip capture or while egui uses the
/// pointer (a scrollbar or panel drag), on every move over the find bar,
/// popover, tab context menu, an open panel, or a scrollable confirmation job
/// list, and when the hovered strip element, scrollbar, update-notice, or
/// confirmation-modal target changes (a pane divider counts: entering or
/// leaving one requests a frame), including one frame on leaving chrome to
/// clear its hover. Motion over the grid alone paints nothing.
pub(crate) fn pointer_repaint(
    previous: ChromeHover,
    current: ChromeHover,
    egui_using_pointer: bool,
) -> bool {
    egui_using_pointer
        || matches!(
            current,
            ChromeHover::SearchBar
                | ChromeHover::Popover
                | ChromeHover::TabMenu
                | ChromeHover::Panel
                | ChromeHover::ConfirmClose(crate::renderer::confirm_ui::ConfirmTarget::JobList)
        )
        || current != previous
}

/// True when a titlebar press at `now` completes a double-click: a previous
/// press exists and falls within `threshold_ms`. Pure for headless testing.
pub(crate) fn is_titlebar_double_click(
    now: Instant,
    last: Option<Instant>,
    threshold_ms: u64,
) -> bool {
    matches!(last, Some(t) if now.duration_since(t).as_millis() <= u128::from(threshold_ms))
}

/// Multi-click chain: last grid press time, view cell, and count
/// (1 single, 2 word, 3 line, 4 command output). The 3rd and 4th presses match
/// anywhere on the same view row; the 2nd needs the exact cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ClickState {
    pub time: Instant,
    pub pos: (usize, usize),
    pub count: u8,
}

/// Next click count for a press at `pos`/`now`. Pure for headless testing:
/// outside the threshold or after a quadruple-click the chain restarts at 1.
pub(crate) fn next_click_count(
    now: Instant,
    last: Option<ClickState>,
    pos: (usize, usize),
    threshold_ms: u64,
) -> u8 {
    let Some(last) = last else {
        return 1;
    };
    if now.duration_since(last.time).as_millis() > u128::from(threshold_ms) {
        return 1;
    }
    if last.count >= 4 {
        return 1;
    }
    if last.count == 2 || last.count == 3 {
        // Triple/quadruple-click: same view row is enough.
        if last.pos.1 == pos.1 {
            return last.count + 1;
        }
        return 1;
    }
    if last.pos == pos {
        return 2;
    }
    1
}

/// `SelCell` snapshot of one global line for word/line math.
fn sel_cells_for_global(grid: &crate::grid::Grid, global: usize) -> Vec<crate::selection::SelCell> {
    grid.global_line_cells(global)
        .map(|row| {
            row.into_iter()
                .map(|c| crate::selection::SelCell {
                    text: c.cluster(),
                    width: c.width,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Word bounds at (`col`, `global`), clamped to the grid width.
fn word_bounds_at(
    grid: &crate::grid::Grid,
    col: usize,
    global: usize,
    config: &crate::config::SelectionConfig,
) -> (usize, usize) {
    let cols = grid.cols();
    if cols == 0 {
        return (0, 0);
    }
    let row = sel_cells_for_global(grid, global);
    if row.is_empty() {
        return (
            col.min(cols.saturating_sub(1)),
            col.min(cols.saturating_sub(1)),
        );
    }
    let (mut sx, mut ex) = crate::selection::expand_word(&row, col, config);
    sx = sx.min(cols.saturating_sub(1));
    ex = ex.min(cols.saturating_sub(1));
    (sx, ex)
}

/// Trimmed line end (inclusive) at `global`, clamped to the grid width.
fn line_end_at(grid: &crate::grid::Grid, global: usize) -> usize {
    let cols = grid.cols();
    if cols == 0 {
        return 0;
    }
    let row = sel_cells_for_global(grid, global);
    if row.is_empty() {
        return cols.saturating_sub(1);
    }
    crate::selection::expand_line(&row)
        .1
        .min(cols.saturating_sub(1))
}

fn mouse_bit(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(1),
        MouseButton::Middle => Some(2),
        MouseButton::Right => Some(4),
        _ => None,
    }
}

impl App {
    /// Active tab's mouse-reporting state, ignoring the `Shift` override.
    /// Used so an already-reported PTY drag/release still finishes cleanly if
    /// `Shift` is pressed before release.
    fn active_mouse_report_state(&self) -> Option<(MouseMode, bool)> {
        let tab = self.active_tab()?;
        let mode = tab.terminal.mouse_mode();
        if !mode.enabled() {
            return None;
        }
        Some((mode, tab.terminal.mouse_sgr()))
    }

    /// Active mouse-reporting state, or `None` for local handling.
    /// `Shift` held forces local selection/scroll (override).
    fn mouse_report_state(&self) -> Option<(MouseMode, bool)> {
        if self.modifiers.shift_key() {
            return None;
        }
        self.active_mouse_report_state()
    }

    /// Lowest held button (`0=left, 1=middle, 2=right`) among presses that were
    /// actually reported to the active tab's PTY.
    fn reported_button_base(&self) -> Option<u8> {
        let active_id = self.active_tab()?.id;
        let reported = self.mouse_reported.filter(|r| r.tab == active_id)?;
        if reported.buttons & 1 != 0 {
            Some(0)
        } else if reported.buttons & 2 != 0 {
            Some(1)
        } else if reported.buttons & 4 != 0 {
            Some(2)
        } else {
            None
        }
    }

    fn record_reported_press(&mut self, tab: u64, bit: u8, cell: (usize, usize)) {
        match self.mouse_reported.as_mut() {
            Some(reported) if reported.tab == tab => {
                reported.buttons |= bit;
                reported.last_cell = cell;
            }
            _ => {
                self.mouse_reported = Some(ReportedMouse {
                    tab,
                    buttons: bit,
                    last_cell: cell,
                });
            }
        }
    }

    fn clear_reported_button(&mut self, bit: u8) {
        if let Some(reported) = self.mouse_reported.as_mut() {
            reported.buttons &= !bit;
            if reported.buttons == 0 {
                self.mouse_reported = None;
            }
        }
    }

    /// Clear `bit` from the active tab's reported press set and return its last
    /// reported cell when that button was actually reported on this tab.
    fn take_reported_release(&mut self, bit: u8) -> Option<(usize, usize)> {
        let active_id = self.active_tab().map(|t| t.id);
        let reported = self.mouse_reported.as_mut()?;
        if Some(reported.tab) != active_id {
            self.mouse_reported = None;
            return None;
        }
        if reported.buttons & bit == 0 {
            return None;
        }
        let last_cell = reported.last_cell;
        reported.buttons &= !bit;
        if reported.buttons == 0 {
            self.mouse_reported = None;
        }
        Some(last_cell)
    }

    fn send_to_active_pty(&self, bytes: Option<Vec<u8>>) -> bool {
        if let (Some(data), Some(tab)) = (bytes, self.active_tab()) {
            tab.pty.write(data)
        } else {
            false
        }
    }

    /// Forward pointer motion to the active PTY when mouse reporting owns it.
    /// Returns `true` when mouse reporting handled (or suppressed) the motion
    /// so local selection does not also run. Split from [`Self::on_cursor_moved`]
    /// so motion/dedup rules are testable without a renderer.
    fn route_mouse_motion_at(&mut self, cell: Option<(usize, usize)>) -> bool {
        // An in-progress local selection (e.g. started with Shift held) owns
        // motion until release, even if Shift is released mid-drag.
        if self.active_tab().is_some_and(|t| t.selecting) {
            self.last_mouse_report = None;
            return false;
        }
        let held_base = self.reported_button_base();
        let report_state = if held_base.is_some() {
            self.active_mouse_report_state()
        } else {
            self.mouse_report_state()
        };
        let Some((mode, sgr)) = report_state else {
            self.last_mouse_report = None;
            return false;
        };
        let button_held = held_base.is_some();
        if !mode.reports_motion(button_held) {
            self.last_mouse_report = None;
            return true;
        }
        let Some((col, view_row)) = cell else {
            return true;
        };
        let tab_id = self.active_tab().unwrap().id;
        let state = MotionState {
            tab: tab_id,
            cell: (col, view_row),
            button: held_base,
            modifiers: self.modifiers,
            mode,
            sgr,
        };
        if self.last_mouse_report == Some(state) {
            return true;
        }
        let bytes = match held_base {
            Some(base) => {
                crate::input::encode_mouse_drag(base, col, view_row, &self.modifiers, sgr)
            }
            None => crate::input::encode_mouse_hover(col, view_row, &self.modifiers, sgr),
        };
        if self.send_to_active_pty(bytes) {
            self.last_mouse_report = Some(state);
            if let Some(reported) = self.mouse_reported.as_mut()
                && reported.tab == tab_id
            {
                reported.last_cell = (col, view_row);
            }
        }
        true
    }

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
            let grid = tab.terminal.grid();
            match mode {
                crate::selection::SelectMode::Char => (
                    CellPos {
                        x: anchor.x,
                        y: anchor.y,
                    },
                    CellPos { x: col, y: g },
                ),
                crate::selection::SelectMode::Word => {
                    let (asx, aex) =
                        word_bounds_at(grid, anchor.x, anchor.y, &self.config.selection);
                    let (csx, cex) = word_bounds_at(grid, col, g, &self.config.selection);
                    // Same global line: span both words on that line.
                    if anchor.y == g {
                        let s = asx.min(csx);
                        let e = aex.max(cex);
                        // Direction follows the drag so further motion is stable.
                        if (g, col) < (anchor.y, anchor.x) {
                            (CellPos { x: e, y: g }, CellPos { x: s, y: g })
                        } else {
                            (CellPos { x: s, y: g }, CellPos { x: e, y: g })
                        }
                    } else if g > anchor.y {
                        (
                            CellPos {
                                x: asx,
                                y: anchor.y,
                            },
                            CellPos { x: cex, y: g },
                        )
                    } else {
                        (
                            CellPos {
                                x: aex,
                                y: anchor.y,
                            },
                            CellPos { x: csx, y: g },
                        )
                    }
                }
                crate::selection::SelectMode::Line => {
                    let (lo, hi) = (anchor.y.min(g), anchor.y.max(g));
                    let end = line_end_at(grid, hi);
                    // Anchor stays at the pressed end so direction survives.
                    if g < anchor.y {
                        (
                            CellPos {
                                x: end,
                                y: anchor.y,
                            },
                            CellPos { x: 0, y: lo },
                        )
                    } else {
                        (CellPos { x: 0, y: lo }, CellPos { x: end, y: hi })
                    }
                }
            }
        };
        if let Some(tab) = self.active_tab_mut()
            && let Some(sel) = tab.selection.as_mut()
        {
            sel.anchor = anchor;
            sel.update(active);
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
        }
    }

    pub(crate) fn on_cursor_left(&mut self) {
        self.last_mouse_report = None;
        self.cursor_pos = None;
        self.tab_drag.pointer_gone();
        self.set_link_cursor_icon(winit::window::CursorIcon::Default);
        self.update_chrome_hover(None);
    }

    /// Chrome element under physical `(x, y)`, judged like the last painted
    /// frame. Hit tests are explicit: egui's area rects cannot tell the grid
    /// from chrome, because the scrollbar area spans the window while shown.
    fn chrome_hover_at(&self, x: f32, y: f32) -> ChromeHover {
        let Some(renderer) = self.renderer.as_ref() else {
            return ChromeHover::None;
        };
        if self.confirm_close.is_some() {
            return ChromeHover::ConfirmClose(renderer.confirm_close_target(x, y));
        }
        if self.settings.open || self.logs.open || self.whatsnew.is_some() {
            return ChromeHover::Panel;
        }
        // The tab context menu floats above the tab bar, find bar, and grid.
        if self.tab_menu.is_some() && renderer.over_tab_menu(x, y) {
            return ChromeHover::TabMenu;
        }
        if self.search_open() && renderer.over_search_bar(x, y) {
            return ChromeHover::SearchBar;
        }
        if self.bg_popover_open && renderer.over_tab_popover(x, y) {
            return ChromeHover::Popover;
        }
        if let Some(target) = renderer.update_notice_target(x, y) {
            return ChromeHover::UpdateNotice(target);
        }
        if renderer.over_tab_bar(y, self.tabs.len()) {
            return match renderer.tab_strip_target(x, y) {
                crate::tabbar::StripTarget::Empty => ChromeHover::None,
                target => ChromeHover::Strip(target),
            };
        }
        // Dividers resize panes; they sit between pane rectangles, so no
        // scrollbar or gutter shares their pixels.
        if let Some(divider) = self.divider_under(x, y) {
            return ChromeHover::Divider(divider.axis);
        }
        // The scrollbar of whichever pane is under the pointer.
        if let Some((id, rect)) = self.pane_under(x, y)
            && renderer.over_scrollbar_in(rect, x)
            && self
                .active_tab()
                .and_then(|tab| tab.pane(id))
                .is_some_and(|pane| pane.scrollbar.interactive(pane.terminal.grid().is_alt()))
        {
            return ChromeHover::Scrollbar;
        }
        // Prompt-gutter marks are inspected on the focused pane.
        if let Some((rect, (_, rows))) = self.target_pane_geometry()
            && let Some(view_row) = renderer.prompt_gutter_row_in(rect, rows, x, y)
        {
            let mode = self.prompt_indicator_mode();
            if self
                .active_tab()
                .is_some_and(|tab| tab.terminal.prompt_hover_at(view_row, mode).is_some())
            {
                return ChromeHover::PromptGutter(view_row);
            }
        }
        ChromeHover::None
    }

    /// egui reports `repaint` for every pointer event; request a frame only
    /// when [`pointer_repaint`] says chrome can change. Otherwise collapse
    /// the pending egui motion, so unpainted moves cannot pile up.
    fn update_chrome_hover(&mut self, pos: Option<(f32, f32)>) {
        let current = pos.map_or(ChromeHover::None, |(x, y)| self.chrome_hover_at(x, y));
        let previous = std::mem::replace(&mut self.chrome_hover, current);
        let hover_repaint = self.sync_tab_hover(pos);
        let using = self.tab_drag.captures_pointer()
            || self
                .renderer
                .as_ref()
                .is_some_and(|r| r.egui_is_using_pointer());
        if pointer_repaint(previous, current, using) || hover_repaint {
            if let Some(w) = self.window.as_ref() {
                crate::perf::add(crate::perf::Metric::RequestPointer, 1);
                w.request_redraw();
            }
        } else if let Some(r) = self.renderer.as_mut() {
            r.coalesce_pointer_motion();
        }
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
        if let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
        self.sync_menu(false);
    }

    /// Update-notice element under the last known cursor position, as
    /// painted by the last egui pass.
    fn update_notice_under_cursor(&self) -> Option<crate::renderer::update_ui::NoticeTarget> {
        let (x, y) = self.cursor_pos?;
        self.renderer.as_ref()?.update_notice_target(x, y)
    }

    pub(crate) fn on_mouse_input(
        &mut self,
        button: MouseButton,
        state: ElementState,
        egui_consumed: bool,
    ) {
        // A divider press starts a drag and its release ends it; neither
        // reaches the panes underneath.
        if button == MouseButton::Left {
            match state {
                ElementState::Pressed if self.begin_pane_drag() => {
                    self.update_link_cursor();
                    return;
                }
                ElementState::Released if self.end_pane_drag() => {
                    self.update_link_cursor();
                    return;
                }
                _ => {}
            }
        }
        // A press on a pane focuses it first, then acts there (selection,
        // link open, mouse report), so a click is never delivered to a pane
        // that is about to lose it. Chrome presses never move focus.
        if state == ElementState::Pressed
            && self.confirm_close.is_none()
            && !self.settings.open
            && !self.logs.open
            && self.whatsnew.is_none()
            && self.update_notice_under_cursor().is_none()
            && let Some((x, y)) = self.cursor_pos
            && !self.press_on_chrome(x, y)
        {
            self.focus_pane_under(x, y);
        }
        let hit = PointerHit {
            notice: self.update_notice_under_cursor(),
            cell: self.cell_under_cursor(),
            clamped_cell: self
                .cell_under_cursor()
                .or_else(|| self.clamped_cell_under_cursor()),
            gutter_row: self.prompt_gutter_row_under_cursor(),
        };
        self.route_mouse_input(button, state, egui_consumed, hit);
    }

    /// Open the tab context menu for foreground `tab_id` at logical `pos`.
    /// Rejects while settings is open, a tab drag holds the pointer, the bar is
    /// hidden, or `tab_id` is not a live foreground tab.
    pub(crate) fn open_tab_menu_at(&mut self, tab_id: u64, pos: [f32; 2]) -> bool {
        if self.settings.open
            || self.confirm_close.is_some()
            || self.tab_drag.captures_pointer()
            || super::tab::bar_height_points(self.tabs.len(), &self.config.tabbar) <= 0.0
        {
            return false;
        }
        let foreground = self.foreground_count();
        if !self.tab_index(tab_id).is_some_and(|i| i < foreground) {
            return false;
        }
        self.bg_popover_open = false;
        self.tab_hover.dismiss(false);
        self.tab_menu = Some(crate::tabbar::TabContextMenu { tab_id, pos });
        if let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
        true
    }

    fn try_open_tab_menu_at_cursor(&mut self) -> bool {
        let Some((x, y)) = self.cursor_pos else {
            return false;
        };
        let Some((tab_id, pos)) = self.renderer.as_ref().and_then(|r| {
            if !r.over_tab_bar(y, self.tabs.len()) {
                return None;
            }
            let tab_id = r.tab_strip_target(x, y).tab_id()?;
            let scale = r.scale_factor().max(1.0);
            Some((tab_id, [x / scale, y / scale]))
        }) else {
            return false;
        };
        self.open_tab_menu_at(tab_id, pos)
    }

    /// [`Self::on_mouse_input`] with the update-notice hit-test and grid cell
    /// resolved, so routing is testable without a renderer. egui has already
    /// seen the event (its buttons click there); here a press on the notice is
    /// chrome.
    #[cfg(test)]
    fn route_mouse_input_at(
        &mut self,
        button: MouseButton,
        state: ElementState,
        egui_consumed: bool,
        notice: Option<crate::renderer::update_ui::NoticeTarget>,
        cell: Option<(usize, usize)>,
        clamped_cell: Option<(usize, usize)>,
    ) {
        self.route_mouse_input(
            button,
            state,
            egui_consumed,
            PointerHit {
                notice,
                cell,
                clamped_cell,
                gutter_row: None,
            },
        );
    }

    fn route_mouse_input(
        &mut self,
        button: MouseButton,
        state: ElementState,
        egui_consumed: bool,
        hit: PointerHit,
    ) {
        // Any mouse press dismisses the tab hover tooltip cleanly and keeps it
        // suppressed on the clicked tab until the pointer moves away.
        if state == ElementState::Pressed {
            self.dismiss_tab_hover(true);
        }
        let PointerHit {
            notice,
            cell,
            clamped_cell,
            gutter_row,
        } = hit;
        // Tab context menu owns presses over its own rect (before tab-bar drag
        // or titlebar drag can inspect the same coordinates). Outside presses
        // re-open on another right-clicked tab, let left-clicks on interactive
        // chrome act in one click, or dismiss cleanly without leaking into the
        // terminal grid.
        if state == ElementState::Pressed && self.tab_menu.is_some() {
            if self.cursor_over_tab_menu() {
                self.last_mouse_report = None;
                return;
            }
            if button == MouseButton::Right && self.try_open_tab_menu_at_cursor() {
                self.last_mouse_report = None;
                return;
            }
            self.tab_menu = None;
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
            let interactive_chrome = button == MouseButton::Left
                && (notice.is_some()
                    || self.cursor_pos.is_some_and(|(x, y)| {
                        let Some(r) = self.renderer.as_ref() else {
                            return false;
                        };
                        (r.over_tab_bar(y, self.tabs.len())
                            && r.tab_strip_target(x, y) != crate::tabbar::StripTarget::Empty)
                            || self.press_on_search_bar(x, y)
                            || (self.bg_popover_open && r.over_tab_popover(x, y))
                            || self.over_target_scrollbar(x)
                    }));
            if !interactive_chrome {
                self.last_mouse_report = None;
                return;
            }
        }
        // A press anywhere but the popover (or its tray toggle) dismisses
        // the menu, then continues as a normal click. The tray press is
        // excluded on left-click so its release toggles the popover once.
        if state == ElementState::Pressed
            && self.bg_popover_open
            && let Some((x, y)) = self.cursor_pos
        {
            let over_chrome = self.renderer.as_ref().is_some_and(|r| {
                r.over_tab_popover(x, y)
                    || (button == MouseButton::Left
                        && matches!(
                            r.tab_strip_target(x, y),
                            crate::tabbar::StripTarget::BackgroundTray
                        ))
            });
            if !over_chrome {
                self.bg_popover_open = false;
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
        }
        if button == MouseButton::Left {
            if state == ElementState::Pressed {
                // A fresh press also retires a focus-loss release guard when
                // the previous button was released outside this window.
                self.tab_drag = crate::tabbar::TabDrag::default();
            } else if self.tab_drag.release() {
                self.last_mouse_report = None;
                self.mouse_pressed &= !1;
                self.clear_reported_button(1);
                return;
            }
        }
        if self.tab_drag.captures_pointer() {
            self.last_mouse_report = None;
            if state == ElementState::Released
                && let Some(bit) = mouse_bit(button)
            {
                self.mouse_pressed &= !bit;
                self.clear_reported_button(bit);
            }
            return;
        }
        // While the close-confirmation modal is open, all pointer presses belong
        // to the modal (handled by egui) and never reach selection, links,
        // chrome, or terminal mouse reporting. Releases still flow through so a
        // drag started beforehand cannot stick.
        if self.confirm_close.is_some() && state == ElementState::Pressed {
            self.last_mouse_report = None;
            return;
        }
        // While the settings panel is open, presses over egui chrome belong
        // to the panel (window drag, widget clicks), not to
        // terminal selection. Releases always flow through so a drag started
        // before the panel opened can't stick.
        if self.settings.open && egui_consumed && state == ElementState::Pressed {
            self.last_mouse_report = None;
            return;
        }
        let is_grid_button = matches!(
            button,
            MouseButton::Left | MouseButton::Middle | MouseButton::Right
        );
        if is_grid_button {
            self.last_mouse_report = None;
            match state {
                ElementState::Pressed => {
                    // The update notice floats over the grid: its press is
                    // chrome, so it never selects, reports, opens a link
                    // underneath, or takes focus from egui.
                    if notice.is_some() {
                        return;
                    }
                    if self
                        .cursor_pos
                        .is_some_and(|(x, y)| self.press_on_chrome(x, y))
                    {
                        if button == MouseButton::Right && self.try_open_tab_menu_at_cursor() {
                            return;
                        }
                        if button == MouseButton::Left
                            && let Some((x, y)) = self.cursor_pos
                            && let Some(renderer) = self.renderer.as_ref()
                            && renderer.over_tab_bar(y, self.tabs.len())
                        {
                            let scale = renderer.scale_factor().max(1.0);
                            let source = renderer
                                .tab_strip_source(x, y)
                                .filter(|(id, _)| self.can_drag_tab(*id));
                            self.tab_drag.begin(source, [x / scale, y / scale]);
                        }
                        // Merged macOS titlebar: single click on empty chrome
                        // drags the window like Brave, double-click toggles
                        // native zoom. No-op on other platforms.
                        if cfg!(target_os = "macos") {
                            self.handle_titlebar_press(button);
                        }
                        return;
                    }
                    // Grid press takes keyboard focus back from egui: a
                    // stale text/chrome focus would otherwise keep eating
                    // keys through the `consumed` flag. The settings panel
                    // keeps its focus (it owns the keyboard while open).
                    if !self.settings.open
                        && let Some(r) = self.renderer.as_mut()
                    {
                        r.surrender_egui_focus();
                    }
                    // Left-clicking an OSC 133 prompt indicator in the left
                    // gutter selects that command's output (never reaches mouse
                    // reporting or starts a cell drag).
                    if button == MouseButton::Left
                        && let Some(view_row) = gutter_row
                    {
                        let mode = self.prompt_indicator_mode();
                        if self
                            .active_tab()
                            .is_some_and(|t| t.terminal.prompt_hover_at(view_row, mode).is_some())
                        {
                            self.select_command_output_for_gutter_row(view_row);
                            return;
                        }
                    }
                    // Cmd/Ctrl+click on a link opens it and never reaches
                    // the app or the selection (checked before mouse
                    // reporting so links stay clickable inside TUIs).
                    if button == MouseButton::Left && self.open_link_at_cursor() {
                        self.link_press = true;
                        return;
                    }
                    if let Some(bit) = mouse_bit(button) {
                        self.mouse_pressed |= bit;
                    }
                    if let Some((mode, sgr)) = self.mouse_report_state() {
                        let Some((col, view_row)) = cell else {
                            return;
                        };
                        let bytes = crate::input::encode_mouse_press(
                            button,
                            col,
                            view_row,
                            &self.modifiers,
                            sgr,
                        );
                        if self.send_to_active_pty(bytes) {
                            let tab_id = self.active_tab().unwrap().id;
                            if let Some(bit) = mouse_bit(button) {
                                self.record_reported_press(tab_id, bit, (col, view_row));
                            }
                            // Seed motion deduplication at the press cell so
                            // subpixel jitter during a click does not emit a
                            // spurious same-cell drag before leaving the cell.
                            if mode.reports_motion(true) {
                                self.last_mouse_report = Some(MotionState {
                                    tab: tab_id,
                                    cell: (col, view_row),
                                    button: self.reported_button_base(),
                                    modifiers: self.modifiers,
                                    mode,
                                    sgr,
                                });
                            }
                        }
                        return;
                    }
                    // Local fallback below only selects with the left button.
                    if button != MouseButton::Left {
                        return;
                    }
                }
                ElementState::Released => {
                    let held = mouse_bit(button).is_some_and(|bit| self.mouse_pressed & bit != 0);
                    if let Some(bit) = mouse_bit(button) {
                        self.mouse_pressed &= !bit;
                    }
                    let reported_fallback =
                        mouse_bit(button).and_then(|bit| self.take_reported_release(bit));
                    // The press opened a link: swallow its release.
                    if button == MouseButton::Left && self.link_press {
                        self.link_press = false;
                        return;
                    }
                    // A release over the notice without a terminal press
                    // (a notice click) is not reported either. A grid drag
                    // ending there still finishes normally.
                    if notice.is_some() && !held {
                        return;
                    }
                    // Only report releases that match a PTY-reported press on
                    // this tab (bypassing Shift and clamping off-grid releases
                    // so the app never gets stuck with a held button).
                    if let Some(fallback_cell) = reported_fallback {
                        if let Some((mode, sgr)) = self.active_mouse_report_state() {
                            let (col, view_row) = clamped_cell.unwrap_or(fallback_cell);
                            let bytes = crate::input::encode_mouse_release(
                                button,
                                col,
                                view_row,
                                &self.modifiers,
                                sgr,
                            );
                            if self.send_to_active_pty(bytes) {
                                let remaining = self.reported_button_base();
                                if mode.reports_motion(remaining.is_some()) {
                                    self.last_mouse_report = Some(MotionState {
                                        tab: self.active_tab().unwrap().id,
                                        cell: (col, view_row),
                                        button: remaining,
                                        modifiers: self.modifiers,
                                        mode,
                                        sgr,
                                    });
                                }
                            }
                        }
                        return;
                    }
                    if button != MouseButton::Left {
                        return;
                    }
                }
            }
        }
        match (button, state) {
            (MouseButton::Left, ElementState::Pressed) => {
                let now = Instant::now();
                let Some((col, view_row)) = cell else {
                    return;
                };
                let Some(global) = self.view_to_global(view_row) else {
                    return;
                };
                let count = next_click_count(
                    now,
                    self.last_click,
                    (col, view_row),
                    self.config.selection.double_click_ms,
                );
                self.last_click = Some(ClickState {
                    time: now,
                    pos: (col, view_row),
                    count,
                });
                match count {
                    2 => {
                        // Double-click: word on this visual row; hold-and-drag
                        // extends by words (`select_mode` drives the motion).
                        let (sx, ex, cols) = match self.active_tab() {
                            Some(tab) => {
                                let row_cells: Vec<crate::selection::SelCell> = tab
                                    .terminal
                                    .grid()
                                    .view_rows()
                                    .get(view_row)
                                    .map(|r| {
                                        r.iter()
                                            .map(|c| crate::selection::SelCell {
                                                text: c.cluster(),
                                                width: c.width,
                                            })
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                let (sx, ex) = crate::selection::expand_word(
                                    &row_cells,
                                    col,
                                    &self.config.selection,
                                );
                                (sx, ex, tab.terminal.cols())
                            }
                            None => return,
                        };
                        // Clamp to visible cols so a resized row can't overflow.
                        let sx = sx.min(cols.saturating_sub(1));
                        let ex = ex.min(cols.saturating_sub(1));
                        if let Some(tab) = self.active_tab_mut() {
                            tab.selection = Some(Selection {
                                anchor: CellPos { x: sx, y: global },
                                active: CellPos { x: ex, y: global },
                            });
                            tab.selecting = true;
                            tab.select_mode = crate::selection::SelectMode::Word;
                            tab.select_anchor = Some(CellPos { x: col, y: global });
                        }
                        if let Some(w) = self.window.as_ref() {
                            w.request_redraw();
                        }
                        return;
                    }
                    3 => {
                        // Triple-click: whole visual line (trimmed); drag
                        // extends by lines.
                        let (sx, ex) = match self.active_tab() {
                            Some(tab) => {
                                let row_cells: Vec<crate::selection::SelCell> = tab
                                    .terminal
                                    .grid()
                                    .view_rows()
                                    .get(view_row)
                                    .map(|r| {
                                        r.iter()
                                            .map(|c| crate::selection::SelCell {
                                                text: c.cluster(),
                                                width: c.width,
                                            })
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                crate::selection::expand_line(&row_cells)
                            }
                            None => return,
                        };
                        let cols = self.active_tab().map(|t| t.terminal.cols()).unwrap_or(1);
                        let sx = sx.min(cols.saturating_sub(1));
                        let ex = ex.min(cols.saturating_sub(1));
                        if let Some(tab) = self.active_tab_mut() {
                            tab.selection = Some(Selection {
                                anchor: CellPos { x: sx, y: global },
                                active: CellPos { x: ex, y: global },
                            });
                            tab.selecting = true;
                            tab.select_mode = crate::selection::SelectMode::Line;
                            tab.select_anchor = Some(CellPos { x: col, y: global });
                        }
                        if let Some(w) = self.window.as_ref() {
                            w.request_redraw();
                        }
                        return;
                    }
                    4 => {
                        // Quadruple-click: select the enclosing OSC 133 command
                        // output block; falls back cleanly to a fresh single
                        // click when no marked command covers this row.
                        if self.select_command_output_at_global(global) {
                            return;
                        }
                        self.last_click = Some(ClickState {
                            time: now,
                            pos: (col, view_row),
                            count: 1,
                        });
                    }
                    _ => {}
                }
                if let Some(tab) = self.active_tab_mut() {
                    tab.selection = Some(Selection::new(CellPos { x: col, y: global }));
                    tab.selecting = true;
                    tab.select_mode = crate::selection::SelectMode::Char;
                    tab.select_anchor = Some(CellPos { x: col, y: global });
                }
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            (MouseButton::Left, ElementState::Released) => {
                let selecting = self.active_tab().is_some_and(|t| t.selecting);
                if !selecting {
                    return;
                }
                if let Some(tab) = self.active_tab_mut() {
                    tab.selecting = false;
                    tab.select_anchor = None;
                    tab.select_mode = crate::selection::SelectMode::Char;
                    if tab.selection.as_ref().is_some_and(|s| s.is_empty()) {
                        tab.selection = None;
                    }
                }
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            _ => {}
        }
    }

    /// Escape/panel changes cancel the preview, but keep pointer capture until
    /// the primary release so it cannot leak into terminal mouse reporting.
    pub(crate) fn cancel_tab_drag(&mut self) -> bool {
        let cancelled = self.tab_drag.cancel();
        if cancelled && let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
        cancelled
    }

    /// Single click on empty titlebar chrome starts a native window drag;
    /// double-click toggles native macOS zoom (`set_maximized`, which maps
    /// to `zoom:`). Empty chrome only: tabs, the `+` button and the traffic
    /// lights are excluded by `is_titlebar_drag`. Compiled everywhere so
    /// Linux CI type-checks it; only called on macOS.
    fn handle_titlebar_press(&mut self, button: MouseButton) {
        // Ownership was chosen on the press. A real tab source must never fall
        // through to a native window move, even before its drag threshold.
        if self.tab_drag.source().is_some() {
            self.last_titlebar_click = None;
            return;
        }
        let Some((x_phys, y_phys)) = self.cursor_pos else {
            return;
        };
        let Some(renderer) = self.renderer.as_ref() else {
            return;
        };
        let Some(window) = self.window.as_ref() else {
            return;
        };
        let scale = renderer.scale_factor().max(1.0);
        let screen_w_pts = window.inner_size().width.max(1) as f32 / scale;
        let bar_h = super::tab::bar_height_points(self.tabs.len(), &self.config.tabbar);
        if !crate::tabbar::is_titlebar_drag(
            x_phys / scale,
            y_phys / scale,
            screen_w_pts,
            bar_h,
            &self.config.tabbar,
            renderer.tab_strip_target(x_phys, y_phys),
            self.background_count(),
        ) {
            self.last_titlebar_click = None;
            return;
        }
        if button != MouseButton::Left {
            return;
        }
        let now = Instant::now();
        if is_titlebar_double_click(
            now,
            self.last_titlebar_click,
            self.config.selection.double_click_ms,
        ) {
            self.last_titlebar_click = None;
            window.set_maximized(!window.is_maximized());
        } else {
            self.last_titlebar_click = Some(now);
            let _ = window.drag_window();
        }
    }

    /// Wheel input acts on the pane under the pointer, focused or not.
    pub(crate) fn on_wheel(&mut self, delta: MouseScrollDelta, egui_consumed: bool) {
        let (x, y) = self.cursor_pos.unwrap_or((-1.0, -1.0));
        self.with_pointer_target(x, y, |app| app.on_wheel_at_target(delta, egui_consumed));
    }

    fn on_wheel_at_target(&mut self, delta: MouseScrollDelta, egui_consumed: bool) {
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
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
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
            match delta {
                MouseScrollDelta::LineDelta(_, y) => {
                    let mut n = y.round() as isize;
                    if n == 0 && y != 0.0 {
                        n = y.signum() as isize;
                    }
                    let up = n > 0;
                    for _ in 0..n.abs() {
                        let bytes = crate::input::encode_mouse_wheel(
                            up,
                            col,
                            view_row,
                            &self.modifiers,
                            sgr,
                        );
                        if let Some(data) = bytes
                            && let Some(tab) = self.active_tab()
                        {
                            tab.pty.write(data);
                        }
                    }
                }
                MouseScrollDelta::PixelDelta(pos) => {
                    let fallback = f64::from(self.config.input.pixel_fallback_line_height).max(1.0);
                    let line_height = self
                        .renderer
                        .as_ref()
                        .map(|r| f64::from(r.line_height))
                        .unwrap_or(fallback)
                        .max(1.0);
                    self.wheel_accum += pos.y / line_height;
                    let lines = self.wheel_accum.trunc() as isize;
                    if lines != 0 {
                        self.wheel_accum -= lines as f64;
                        let up = lines > 0;
                        for _ in 0..lines.abs() {
                            let bytes = crate::input::encode_mouse_wheel(
                                up,
                                col,
                                view_row,
                                &self.modifiers,
                                sgr,
                            );
                            if let Some(data) = bytes
                                && let Some(tab) = self.active_tab()
                            {
                                tab.pty.write(data);
                            }
                        }
                    }
                }
            }
            return;
        }
        let lines_per_tick = self.config.input.lines_per_tick;
        match delta {
            MouseScrollDelta::LineDelta(_, y) => {
                self.scroll_terminal((f64::from(y) * lines_per_tick).round() as isize);
            }
            MouseScrollDelta::PixelDelta(pos) => {
                let fallback = f64::from(self.config.input.pixel_fallback_line_height).max(1.0);
                let line_height = self
                    .renderer
                    .as_ref()
                    .map(|r| f64::from(r.line_height))
                    .unwrap_or(fallback)
                    .max(1.0);
                self.wheel_accum += pos.y / line_height;
                let lines = self.wheel_accum.trunc() as isize;
                if lines != 0 {
                    self.wheel_accum -= lines as f64;
                    self.scroll_terminal(lines);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ChromeHover, ClickState, is_titlebar_double_click, next_click_count, pointer_repaint,
    };
    use crate::tabbar::StripTarget;
    use std::time::{Duration, Instant};

    fn mouse_app() -> (super::App, Vec<crate::pty::input::InputReceiver>) {
        let mut app = super::App::new(
            None,
            crate::theme::Theme::default(),
            crate::config::Config::default(),
            crate::app::AppStartup {
                config_path_override: None,
                cli_theme: None,
                config_corrupt: false,
            },
            std::sync::Arc::new(std::sync::Mutex::new(crate::logbuf::LogBuffer::new(10))),
        );
        let mut inputs = Vec::new();
        for id in [37, 91] {
            let (pty, _, input) = crate::pty::test_support::session();
            let mut terminal = crate::term::Terminal::new(20, 2, crate::theme::Theme::default());
            terminal.feed(b"one\r\ntwo\r\nthree\r\nfour\r\n");
            app.tabs.push(crate::app::Tab::new(id, terminal, pty));
            inputs.push(input);
        }
        (app, inputs)
    }

    #[test]
    fn tab_drag_activates_once_and_captures_motion_wheel_other_presses_and_release() {
        use winit::event::{ElementState, MouseButton, MouseScrollDelta};
        let (mut app, inputs) = mouse_app();
        app.tabs[1].selecting = true;
        app.tabs[1].selection = Some(crate::selection::Selection::new(
            crate::selection::CellPos { x: 0, y: 1 },
        ));
        app.tab_drag
            .begin(Some((91, [100.0, 5.0, 200.0, 35.0])), [150.0, 20.0]);
        app.on_cursor_moved(154.0, 20.0);
        assert_eq!(app.active, 0, "jitter is still a click");
        app.on_cursor_moved(170.0, 100.0);
        assert_eq!(app.tabs[app.active].id, 91);
        app.on_mouse_input(MouseButton::Right, ElementState::Pressed, false);
        assert_eq!(
            app.mouse_pressed, 0,
            "chrome presses do not become terminal buttons"
        );
        app.on_wheel(MouseScrollDelta::LineDelta(0.0, 3.0), false);
        assert_eq!(
            app.tabs[1].terminal.scroll_offset(),
            0,
            "wheel over the captured grid does not scroll it"
        );
        app.on_mouse_input(MouseButton::Left, ElementState::Released, false);
        assert!(
            app.tabs[1].selecting,
            "a strip release does not finalize a terminal selection"
        );
        assert!(inputs.iter().all(|input| input.try_recv().is_err()));
        assert!(!app.tab_drag.captures_pointer());
        assert!(app.terminal_owns_keyboard());
        app.on_ime(&winit::event::Ime::Commit("é".into()));
        assert_eq!(inputs[1].try_recv().unwrap(), "é".as_bytes());
        assert!(inputs[0].try_recv().is_err());
    }

    #[test]
    fn cancelled_drag_keeps_its_release_guard_across_escape_or_focus_loss() {
        use winit::event::{ElementState, MouseButton};
        for lose_focus in [false, true] {
            let (mut app, inputs) = mouse_app();
            app.tab_drag
                .begin(Some((91, [100.0, 5.0, 200.0, 35.0])), [150.0, 20.0]);
            app.on_cursor_moved(350.0, 20.0);
            app.tabs[1].selecting = true;
            if lose_focus {
                app.on_focused(false);
                assert!(!app.tab_drag.captures_pointer());
                app.on_focused(true);
            } else {
                assert!(app.cancel_tab_drag());
                assert!(app.tab_drag.captures_pointer());
            }
            assert_eq!(app.tab_drag.source(), None);
            app.on_mouse_input(MouseButton::Left, ElementState::Released, false);
            assert!(
                app.tabs[1].selecting,
                "cancelled release still belongs to the strip"
            );
            assert!(inputs.iter().all(|input| input.try_recv().is_err()));
            assert!(app.tab_drag.suppress_clicks());
        }
    }

    #[test]
    fn lone_foreground_press_captures_release_without_cancelling_the_click_or_losing_input() {
        use winit::event::{ElementState, MouseButton};
        for background_count in [1, 3] {
            let (mut app, inputs) = mouse_app();
            app.park_tab(91);
            for i in 1..background_count {
                let (pty, _, _) = crate::pty::test_support::session();
                let mut tab = crate::app::Tab::new(
                    100 + i,
                    crate::term::Terminal::new(20, 2, crate::theme::Theme::default()),
                    pty,
                );
                tab.background = true;
                app.tabs.push(tab);
            }
            app.peek_background_tab(91);
            assert_eq!(app.foreground_count(), 1);
            assert_eq!(app.background_count(), background_count as usize);
            // Use the same model rule as the native mouse press, rather than
            // the widget harness's independent foreground-label count.
            let source = app
                .can_drag_tab(37)
                .then_some((37, [100.0, 5.0, 200.0, 35.0]));
            app.tab_drag.begin(source, [150.0, 20.0]);
            app.reconcile_tab_drag();
            assert_eq!(app.tab_drag.source(), None);
            assert!(app.tab_drag.captures_pointer());
            app.on_cursor_moved(152.0, 20.0);
            app.on_mouse_input(MouseButton::Left, ElementState::Released, false);
            assert!(!app.tab_drag.suppress_clicks());
            assert!(!app.tab_drag.captures_pointer());
            assert!(inputs.iter().all(|input| input.try_recv().is_err()));

            // Apply the strip's selected stable ID as redraw does. Leaving
            // the peek must keep the background task parked and route input
            // to the foreground terminal again.
            app.switch_tab(app.tab_index(37).unwrap());
            assert!(!app.is_peeking());
            assert_eq!(app.tabs[app.active].id, 37);
            assert!(app.tabs[app.tab_index(91).unwrap()].background);
            assert!(app.terminal_owns_keyboard());
            app.on_ime(&winit::event::Ime::Commit("é".into()));
            assert_eq!(inputs[0].try_recv().unwrap(), "é".as_bytes());
            assert!(inputs[1].try_recv().is_err());
        }
    }

    #[test]
    fn pointer_motion_repaints_only_when_chrome_under_it_can_change() {
        use ChromeHover::*;
        let tab = |i| Strip(StripTarget::Tab(i));
        let close = |i| Strip(StripTarget::Close(i));
        let park = |i| Strip(StripTarget::Park(i));
        // Moving over the grid: no frames, whatever the position.
        assert!(!pointer_repaint(None, None, false));
        // Within one tab, × or `+`, or along the visible scrollbar: nothing
        // changes on screen. Entering, switching and leaving do.
        for steady in [
            tab(1),
            close(1),
            park(1),
            Strip(StripTarget::NewTab),
            Scrollbar,
            Divider(crate::panes::Axis::Columns),
            Divider(crate::panes::Axis::Rows),
        ] {
            assert!(!pointer_repaint(steady, steady, false), "{steady:?}");
            assert!(pointer_repaint(None, steady, false), "enter {steady:?}");
            assert!(
                pointer_repaint(steady, None, false),
                "exit frame {steady:?}"
            );
        }
        assert!(pointer_repaint(tab(0), tab(1), false));
        assert!(pointer_repaint(tab(1), close(1), false));
        assert!(pointer_repaint(tab(1), park(1), false));
        assert!(pointer_repaint(park(1), tab(1), false));
        assert!(pointer_repaint(Scrollbar, tab(0), false));
        // Sliding from one divider orientation to the other is a change too.
        assert!(pointer_repaint(
            Divider(crate::panes::Axis::Columns),
            Divider(crate::panes::Axis::Rows),
            false
        ));
        // The find bar, popovers, tab context menu, and open panels have
        // per-widget hover: every move.
        for busy in [SearchBar, Popover, TabMenu, Panel] {
            assert!(pointer_repaint(busy, busy, false));
            assert!(pointer_repaint(busy, None, false));
        }
        // A drag egui owns (scrollbar thumb, panel window) follows every move,
        // even over the grid.
        assert!(pointer_repaint(None, None, true));
        assert!(pointer_repaint(Scrollbar, Scrollbar, true));
    }

    #[test]
    fn update_notice_hover_repaints_only_when_its_target_changes() {
        use crate::renderer::update_ui::NoticeTarget::{self, *};
        let notice = ChromeHover::UpdateNotice;
        let all: [NoticeTarget; 4] = [Body, Restart, Later, Open];
        for target in all {
            // Steady over one target: no frame.
            assert!(!pointer_repaint(notice(target), notice(target), false));
            // Entering from the grid or another chrome element: one frame.
            assert!(pointer_repaint(ChromeHover::None, notice(target), false));
            assert!(pointer_repaint(
                ChromeHover::Scrollbar,
                notice(target),
                false
            ));
            // Leaving to the grid: one frame to clear the hover, then none.
            assert!(pointer_repaint(notice(target), ChromeHover::None, false));
            assert!(!pointer_repaint(
                ChromeHover::None,
                ChromeHover::None,
                false
            ));
            for other in all.into_iter().filter(|&t| t != target) {
                assert!(
                    pointer_repaint(notice(target), notice(other), false),
                    "{target:?} -> {other:?}"
                );
            }
        }
    }

    #[test]
    fn confirm_close_modal_gates_hover_and_blocks_grid_presses_wheel_and_focus_dismissal() {
        use crate::renderer::confirm_ui::ConfirmTarget::*;
        use winit::event::{ElementState, MouseButton, MouseScrollDelta};

        let confirm = ChromeHover::ConfirmClose;
        for steady in [Backdrop, Body, Cancel, Confirm] {
            assert!(!pointer_repaint(confirm(steady), confirm(steady), false));
            assert!(pointer_repaint(ChromeHover::None, confirm(steady), false));
        }
        assert!(pointer_repaint(confirm(Body), confirm(Cancel), false));
        assert!(pointer_repaint(confirm(Cancel), confirm(Confirm), false));
        assert!(pointer_repaint(confirm(JobList), confirm(JobList), false));

        let (mut app, inputs) = mouse_app();
        app.tabs[0].running = true;
        app.tabs[0]
            .terminal
            .feed(b"\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h");
        assert!(!app.request_quit(false));
        assert!(app.confirm_close.is_some());

        // Presses and wheel never reach PTY or local selection/scroll.
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Pressed,
            false,
            None,
            Some((2, 0)),
            Some((2, 0)),
        );
        app.on_wheel(MouseScrollDelta::LineDelta(0.0, 3.0), false);
        assert_eq!(app.mouse_pressed, 0);
        assert!(app.tabs[0].selection.is_none());
        assert_eq!(app.tabs[0].terminal.scroll_offset(), 0);
        assert!(inputs[0].try_recv().is_err());

        // Focus loss preserves the confirmation modal.
        app.on_focused(false);
        assert!(app.confirm_close.is_some());
    }

    #[test]
    fn presses_on_the_update_notice_are_chrome() {
        use crate::renderer::update_ui::NoticeTarget;
        use winit::event::{ElementState, MouseButton};
        let (mut app, inputs) = mouse_app();
        for target in [
            NoticeTarget::Body,
            NoticeTarget::Restart,
            NoticeTarget::Later,
            NoticeTarget::Open,
        ] {
            for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
                app.route_mouse_input_at(
                    button,
                    ElementState::Pressed,
                    true,
                    Some(target),
                    None,
                    None,
                );
                assert_eq!(
                    app.mouse_pressed, 0,
                    "{target:?} {button:?} is no grid press"
                );
                assert!(!app.link_press);
                app.route_mouse_input_at(
                    button,
                    ElementState::Released,
                    true,
                    Some(target),
                    None,
                    None,
                );
                assert_eq!(app.mouse_pressed, 0);
            }
        }
        assert!(
            app.tabs
                .iter()
                .all(|t| !t.selecting && t.selection.is_none())
        );
        assert!(inputs.iter().all(|input| input.try_recv().is_err()));

        // Control: the same press off the notice is a terminal press, and a
        // drag that ends over the notice still finishes its selection.
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Pressed,
            false,
            None,
            None,
            None,
        );
        assert_eq!(app.mouse_pressed, 1);
        app.tabs[0].selecting = true;
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Released,
            false,
            Some(NoticeTarget::Later),
            None,
            None,
        );
        assert_eq!(app.mouse_pressed, 0);
        assert!(!app.tabs[0].selecting, "release finalizes the drag");
    }

    #[test]
    fn sgr_click_reports_released_button_and_suppresses_same_cell_drag_jitter() {
        use winit::event::{ElementState, MouseButton};
        let (mut app, inputs) = mouse_app();
        // Enable 1000/1002/1003 + 1006 SGR tracking, matching OpenTUI / opencode.
        app.tabs[0]
            .terminal
            .feed(b"\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h");

        for (button, code) in [
            (MouseButton::Left, 0),
            (MouseButton::Middle, 1),
            (MouseButton::Right, 2),
        ] {
            app.route_mouse_input_at(
                button,
                ElementState::Pressed,
                false,
                None,
                Some((4, 1)),
                Some((4, 1)),
            );
            assert_eq!(
                inputs[0].try_recv().unwrap(),
                format!("\x1b[<{code};5;2M").into_bytes()
            );
            // Subpixel motion inside the same cell must not emit a drag report.
            assert!(app.route_mouse_motion_at(Some((4, 1))));
            assert!(
                inputs[0].try_recv().is_err(),
                "same-cell jitter after {button:?} press must not emit a drag"
            );
            app.route_mouse_input_at(
                button,
                ElementState::Released,
                false,
                None,
                Some((4, 1)),
                Some((4, 1)),
            );
            assert_eq!(
                inputs[0].try_recv().unwrap(),
                format!("\x1b[<{code};5;2m").into_bytes()
            );
            // Same-cell jitter right after release must not emit a redundant hover.
            assert!(app.route_mouse_motion_at(Some((4, 1))));
            assert!(inputs[0].try_recv().is_err());
            // Leaving the cell reports hover immediately.
            assert!(app.route_mouse_motion_at(Some((5, 1))));
            assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<35;6;2M");
        }
    }

    #[test]
    fn sgr_drag_emits_only_after_leaving_press_cell_and_handles_off_grid_release() {
        use winit::event::{ElementState, MouseButton};
        let (mut app, inputs) = mouse_app();
        app.tabs[0].terminal.feed(b"\x1b[?1002h\x1b[?1006h");

        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Pressed,
            false,
            None,
            Some((3, 0)),
            Some((3, 0)),
        );
        assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;4;1M");
        // Staying in (3, 0): no drag.
        assert!(app.route_mouse_motion_at(Some((3, 0))));
        assert!(inputs[0].try_recv().is_err());
        // Moving to (4, 0): drag reported once; repeating (4, 0) deduplicates.
        assert!(app.route_mouse_motion_at(Some((4, 0))));
        assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<32;5;1M");
        assert!(app.route_mouse_motion_at(Some((4, 0))));
        assert!(inputs[0].try_recv().is_err());
        // Release outside the grid uses the clamped edge cell (e.g. tab bar -> row 0).
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Released,
            false,
            None,
            None,
            Some((6, 0)),
        );
        assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;7;1m");

        // Release after cursor left the window altogether falls back to last reported cell.
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Pressed,
            false,
            None,
            Some((2, 1)),
            Some((2, 1)),
        );
        assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;3;2M");
        app.on_cursor_left();
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Released,
            false,
            None,
            None,
            None,
        );
        assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;3;2m");
    }

    #[test]
    fn mouse_reporting_pairs_presses_and_releases_across_shift_chrome_and_tabs() {
        use winit::event::{ElementState, MouseButton};
        use winit::keyboard::ModifiersState;
        let (mut app, inputs) = mouse_app();
        for tab in &mut app.tabs {
            tab.terminal.feed(b"\x1b[?1003h\x1b[?1006h");
        }

        // Unpaired release (e.g. press started on chrome or outside the window)
        // never emits a stray release to the PTY.
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Released,
            false,
            None,
            Some((2, 0)),
            Some((2, 0)),
        );
        assert!(inputs[0].try_recv().is_err());

        // Shift+press forces local selection; releasing Shift before releasing
        // Left must keep selecting and finalize locally without sending to PTY.
        app.modifiers = ModifiersState::SHIFT;
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Pressed,
            false,
            None,
            Some((1, 0)),
            Some((1, 0)),
        );
        assert!(app.tabs[0].selecting);
        assert!(inputs[0].try_recv().is_err());
        app.modifiers = ModifiersState::empty();
        assert!(!app.route_mouse_motion_at(Some((3, 0))));
        assert!(inputs[0].try_recv().is_err());
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Released,
            false,
            None,
            Some((3, 0)),
            Some((3, 0)),
        );
        assert!(!app.tabs[0].selecting);
        assert!(inputs[0].try_recv().is_err());

        // Press reported to PTY, then Shift held before release: matching
        // release still reaches the PTY so the app is not left stuck.
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Pressed,
            false,
            None,
            Some((2, 0)),
            Some((2, 0)),
        );
        assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;3;1M");
        app.modifiers = ModifiersState::SHIFT;
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Released,
            false,
            None,
            Some((2, 0)),
            Some((2, 0)),
        );
        assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<4;3;1m");
        app.modifiers = ModifiersState::empty();

        // Switching tabs while a button is held clears the pending release so
        // it never leaks to the newly active tab.
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Pressed,
            false,
            None,
            Some((2, 0)),
            Some((2, 0)),
        );
        assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;3;1M");
        app.switch_tab(1);
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Released,
            false,
            None,
            Some((2, 0)),
            Some((2, 0)),
        );
        assert!(inputs[0].try_recv().is_err());
        assert!(inputs[1].try_recv().is_err());
    }

    #[test]
    fn sgr_multi_button_chord_reports_each_released_button_and_remaining_drag() {
        use winit::event::{ElementState, MouseButton};
        let (mut app, inputs) = mouse_app();
        app.tabs[0].terminal.feed(b"\x1b[?1002h\x1b[?1006h");

        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Pressed,
            false,
            None,
            Some((1, 0)),
            Some((1, 0)),
        );
        assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;2;1M");
        app.route_mouse_input_at(
            MouseButton::Right,
            ElementState::Pressed,
            false,
            None,
            Some((1, 0)),
            Some((1, 0)),
        );
        assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<2;2;1M");
        // Release Left: reports button 0 release, while Right remains held.
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Released,
            false,
            None,
            Some((1, 0)),
            Some((1, 0)),
        );
        assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;2;1m");
        // Same-cell jitter does not drag yet; moving to (2, 0) drags with Right (34).
        assert!(app.route_mouse_motion_at(Some((1, 0))));
        assert!(inputs[0].try_recv().is_err());
        assert!(app.route_mouse_motion_at(Some((2, 0))));
        assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<34;3;1M");
        // Release Right: reports button 2 release.
        app.route_mouse_input_at(
            MouseButton::Right,
            ElementState::Released,
            false,
            None,
            Some((2, 0)),
            Some((2, 0)),
        );
        assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<2;3;1m");
    }

    #[test]
    fn titlebar_double_click_needs_a_prior_press() {
        let now = Instant::now();
        assert!(!is_titlebar_double_click(now, None, 400));
    }

    #[test]
    fn titlebar_double_click_within_threshold() {
        let first = Instant::now();
        let second = first + Duration::from_millis(200);
        assert!(is_titlebar_double_click(second, Some(first), 400));
    }

    #[test]
    fn titlebar_double_click_outside_threshold() {
        let first = Instant::now();
        let second = first + Duration::from_millis(401);
        assert!(!is_titlebar_double_click(second, Some(first), 400));
    }

    fn click_at(time: Instant, pos: (usize, usize), count: u8) -> ClickState {
        ClickState { time, pos, count }
    }

    #[test]
    fn click_chain_single_double_triple() {
        let t0 = Instant::now();
        assert_eq!(next_click_count(t0, None, (5, 2), 400), 1);
        let t1 = t0 + Duration::from_millis(100);
        assert_eq!(
            next_click_count(t1, Some(click_at(t0, (5, 2), 1)), (5, 2), 400),
            2
        );
        // Third press anywhere on the same row counts as triple.
        let t2 = t1 + Duration::from_millis(100);
        assert_eq!(
            next_click_count(t2, Some(click_at(t1, (5, 2), 2)), (9, 2), 400),
            3
        );
        // Fourth press on the same row counts as quadruple-click (command output).
        let t3 = t2 + Duration::from_millis(100);
        assert_eq!(
            next_click_count(t3, Some(click_at(t2, (9, 2), 3)), (4, 2), 400),
            4
        );
        // Fifth press restarts the chain.
        let t4 = t3 + Duration::from_millis(100);
        assert_eq!(
            next_click_count(t4, Some(click_at(t3, (4, 2), 4)), (4, 2), 400),
            1
        );
    }

    #[test]
    fn click_chain_resets_on_timeout_or_move() {
        let t0 = Instant::now();
        let late = t0 + Duration::from_millis(401);
        assert_eq!(
            next_click_count(late, Some(click_at(t0, (5, 2), 1)), (5, 2), 400),
            1
        );
        let t1 = t0 + Duration::from_millis(50);
        // Different cell breaks a double.
        assert_eq!(
            next_click_count(t1, Some(click_at(t0, (5, 2), 1)), (6, 2), 400),
            1
        );
        // Different row breaks a triple.
        assert_eq!(
            next_click_count(t1, Some(click_at(t0, (5, 2), 2)), (5, 3), 400),
            1
        );
    }

    #[test]
    fn tab_menu_guards_and_outside_grid_dismiss_swallows_press_and_pty_mouse() {
        use winit::event::{ElementState, MouseButton, MouseScrollDelta};
        let (mut app, inputs) = mouse_app();
        app.tabs[0]
            .terminal
            .feed(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");

        // Opening requires settings closed, no active drag, and a live foreground tab.
        app.settings.open = true;
        assert!(!app.open_tab_menu_at(37, [120.0, 20.0]));
        app.settings.open = false;

        app.tab_drag
            .begin(Some((37, [100.0, 5.0, 200.0, 35.0])), [150.0, 20.0]);
        assert!(!app.open_tab_menu_at(37, [120.0, 20.0]));
        app.tab_drag = crate::tabbar::TabDrag::default();

        app.park_tab(91);
        assert!(!app.open_tab_menu_at(91, [120.0, 20.0]));
        assert!(!app.open_tab_menu_at(999, [120.0, 20.0]));

        // Opening closes the background popover.
        app.bg_popover_open = true;
        assert!(app.open_tab_menu_at(37, [120.0, 20.0]));
        assert!(!app.bg_popover_open);
        assert!(app.tab_menu.is_some());

        // Clicking the terminal grid dismisses the menu and swallows the click:
        // neither local selection nor PTY mouse reporting receives it.
        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            assert!(app.open_tab_menu_at(37, [120.0, 20.0]));
            app.route_mouse_input_at(
                button,
                ElementState::Pressed,
                false,
                None,
                Some((2, 0)),
                Some((2, 0)),
            );
            assert_eq!(app.tab_menu, None, "{button:?} outside press dismisses");
            assert_eq!(app.mouse_pressed, 0);
            assert!(!app.tabs[0].selecting);
            assert!(app.tabs[0].selection.is_none());
            assert!(inputs[0].try_recv().is_err());
            app.route_mouse_input_at(
                button,
                ElementState::Released,
                false,
                None,
                Some((2, 0)),
                Some((2, 0)),
            );
            assert!(inputs[0].try_recv().is_err());
        }

        // Focus loss and wheel outside the menu both dismiss it.
        assert!(app.open_tab_menu_at(37, [120.0, 20.0]));
        app.on_focused(false);
        assert_eq!(app.tab_menu, None);

        assert!(app.open_tab_menu_at(37, [120.0, 20.0]));
        app.on_wheel(MouseScrollDelta::LineDelta(0.0, 1.0), false);
        assert_eq!(app.tab_menu, None);
    }

    #[test]
    fn prompt_gutter_hover_repaints_only_on_transitions() {
        use ChromeHover::*;
        assert!(!pointer_repaint(PromptGutter(1), PromptGutter(1), false));
        assert!(pointer_repaint(None, PromptGutter(1), false));
        assert!(pointer_repaint(PromptGutter(1), PromptGutter(2), false));
        assert!(pointer_repaint(PromptGutter(2), None, false));
        assert!(!pointer_repaint(None, None, false));
    }

    #[test]
    fn gutter_click_and_quad_click_select_command_output_and_fallback_without_marks() {
        use winit::event::{ElementState, MouseButton};
        let (mut app, inputs) = mouse_app();
        app.tabs[0].terminal.resize(20, 5);
        app.tabs[0].terminal.clear_scrollback();
        app.tabs[0].terminal.feed(
            b"\x1bc\x1b]133;A\x07$ ls\r\n\x1b]133;C\x07alpha\r\nbeta\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ",
        );
        // Even with mouse reporting on, clicking the gutter selects output locally.
        app.tabs[0].terminal.feed(b"\x1b[?1000h\x1b[?1006h");
        app.route_mouse_input(
            MouseButton::Left,
            ElementState::Pressed,
            false,
            super::PointerHit {
                notice: None,
                cell: None,
                clamped_cell: None,
                gutter_row: Some(0),
            },
        );
        assert!(
            inputs[0].try_recv().is_err(),
            "gutter click never reports to PTY"
        );
        let sel = app.tabs[0].selection.expect("gutter click selected output");
        assert_eq!(sel.anchor.y, 1);
        assert_eq!(sel.active.y, 2);

        // Disable mouse reporting and test quadruple-click on output row 1.
        app.tabs[0].terminal.feed(b"\x1b[?1000l\x1b[?1006l");
        app.tabs[0].selection = None;
        app.last_click = None;
        for _ in 0..4 {
            app.route_mouse_input_at(
                MouseButton::Left,
                ElementState::Pressed,
                false,
                None,
                Some((1, 1)),
                Some((1, 1)),
            );
            app.route_mouse_input_at(
                MouseButton::Left,
                ElementState::Released,
                false,
                None,
                Some((1, 1)),
                Some((1, 1)),
            );
        }
        let quad = app.tabs[0].selection.expect("quad-click selected output");
        assert_eq!(quad.anchor.y, 1);
        assert_eq!(quad.active.y, 2);

        // Quad-clicking an unmarked idle prompt falls back to a fresh single click.
        app.tabs[0].selection = None;
        app.last_click = None;
        for _ in 0..4 {
            app.route_mouse_input_at(
                MouseButton::Left,
                ElementState::Pressed,
                false,
                None,
                Some((1, 3)),
                Some((1, 3)),
            );
        }
        assert_eq!(app.last_click.unwrap().count, 1);
    }
}
