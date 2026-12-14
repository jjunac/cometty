//! Button press/release routing across chrome, tab menus, tab drags and the grid.

use std::time::Instant;

use winit::event::{ElementState, MouseButton};

use crate::app::App;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PointerHit {
    pub(super) notice: Option<crate::renderer::update_ui::NoticeTarget>,
    pub(super) cell: Option<(usize, usize)>,
    pub(super) clamped_cell: Option<(usize, usize)>,
    pub(super) gutter_row: Option<usize>,
}

/// True when a titlebar press at `now` completes a double-click: a previous
/// press exists and falls within `threshold_ms`. Pure for headless testing.
pub(super) fn is_titlebar_double_click(
    now: Instant,
    last: Option<Instant>,
    threshold_ms: u64,
) -> bool {
    matches!(last, Some(t) if now.duration_since(t).as_millis() <= u128::from(threshold_ms))
}

impl App {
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
            || crate::app::tab::bar_height_points(self.tabs.len(), &self.config.tabbar) <= 0.0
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
        self.request_redraw();
        true
    }

    pub(super) fn try_open_tab_menu_at_cursor(&mut self) -> bool {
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
    pub(super) fn route_mouse_input_at(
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

    pub(super) fn route_mouse_input(
        &mut self,
        button: MouseButton,
        state: ElementState,
        egui_consumed: bool,
        hit: PointerHit,
    ) {
        if state == ElementState::Pressed {
            // Any mouse press dismisses the tab hover tooltip cleanly and keeps
            // it suppressed on the clicked tab until the pointer moves away.
            self.dismiss_tab_hover(true);
            // Tab context menu owns presses over its own rect (before tab-bar
            // drag or titlebar drag can inspect the same coordinates). Outside
            // presses re-open on another right-clicked tab, let left-clicks on
            // interactive chrome act in one click, or dismiss cleanly without
            // leaking into the terminal grid.
            if self.tab_menu.is_some() && self.handle_tab_menu_press(button, hit.notice) {
                return;
            }
            self.dismiss_bg_popover_on_press(button);
        }
        if self.handle_tab_drag_mouse(button, state) {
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
        if !matches!(
            button,
            MouseButton::Left | MouseButton::Middle | MouseButton::Right
        ) {
            return;
        }
        self.last_mouse_report = None;
        match state {
            ElementState::Pressed => self.handle_grid_press(button, hit),
            ElementState::Released => self.handle_grid_release(button, hit),
        }
    }

    /// Handle a press while the tab context menu is open. Returns `true` when
    /// the press was consumed (over the menu, re-opened on another tab, or
    /// dismissed outside interactive chrome).
    pub(super) fn handle_tab_menu_press(
        &mut self,
        button: MouseButton,
        notice: Option<crate::renderer::update_ui::NoticeTarget>,
    ) -> bool {
        if self.cursor_over_tab_menu() {
            self.last_mouse_report = None;
            return true;
        }
        if button == MouseButton::Right && self.try_open_tab_menu_at_cursor() {
            self.last_mouse_report = None;
            return true;
        }
        self.tab_menu = None;
        self.request_redraw();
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
            return true;
        }
        false
    }

    /// A press anywhere but the popover (or its tray toggle) dismisses
    /// the menu, then continues as a normal click. The tray press is
    /// excluded on left-click so its release toggles the popover once.
    pub(super) fn dismiss_bg_popover_on_press(&mut self, button: MouseButton) {
        if !self.bg_popover_open {
            return;
        }
        let Some((x, y)) = self.cursor_pos else {
            return;
        };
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
            self.request_redraw();
        }
    }

    /// Track tab-strip drag ownership across presses and releases. Returns
    /// `true` when the tab strip owns the event and routing must stop.
    pub(super) fn handle_tab_drag_mouse(
        &mut self,
        button: MouseButton,
        state: ElementState,
    ) -> bool {
        if button == MouseButton::Left {
            if state == ElementState::Pressed {
                // A fresh press also retires a focus-loss release guard when
                // the previous button was released outside this window.
                self.tab_drag = crate::tabbar::TabDrag::default();
            } else if self.tab_drag.release() {
                self.last_mouse_report = None;
                self.mouse_pressed &= !1;
                self.clear_reported_button(1);
                return true;
            }
        }
        if self.tab_drag.captures_pointer() {
            self.last_mouse_report = None;
            if state == ElementState::Released
                && let Some(bit) = crate::input::mouse_button_bit(button)
            {
                self.mouse_pressed &= !bit;
                self.clear_reported_button(bit);
            }
            return true;
        }
        false
    }

    pub(super) fn handle_chrome_press(&mut self, button: MouseButton) {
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
    }

    pub(super) fn handle_grid_press(&mut self, button: MouseButton, hit: PointerHit) {
        // The update notice floats over the grid: its press is
        // chrome, so it never selects, reports, opens a link
        // underneath, or takes focus from egui.
        if hit.notice.is_some() {
            return;
        }
        if self
            .cursor_pos
            .is_some_and(|(x, y)| self.press_on_chrome(x, y))
        {
            self.handle_chrome_press(button);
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
            && let Some(view_row) = hit.gutter_row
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
        if let Some(bit) = crate::input::mouse_button_bit(button) {
            self.mouse_pressed |= bit;
        }
        if self.report_mouse_press(button, hit.cell) {
            return;
        }
        // Local fallback below only selects with the left button.
        if button != MouseButton::Left {
            return;
        }
        self.handle_local_selection_press(hit.cell);
    }

    pub(super) fn handle_grid_release(&mut self, button: MouseButton, hit: PointerHit) {
        let held =
            crate::input::mouse_button_bit(button).is_some_and(|bit| self.mouse_pressed & bit != 0);
        if let Some(bit) = crate::input::mouse_button_bit(button) {
            self.mouse_pressed &= !bit;
        }
        let reported_fallback =
            crate::input::mouse_button_bit(button).and_then(|bit| self.take_reported_release(bit));
        // The press opened a link: swallow its release.
        if button == MouseButton::Left && self.link_press {
            self.link_press = false;
            return;
        }
        // A release over the notice without a terminal press
        // (a notice click) is not reported either. A grid drag
        // ending there still finishes normally.
        if hit.notice.is_some() && !held {
            return;
        }
        // Only report releases that match a PTY-reported press on
        // this tab (bypassing Shift and clamping off-grid releases
        // so the app never gets stuck with a held button).
        if let Some(fallback_cell) = reported_fallback {
            self.report_mouse_release(button, hit.clamped_cell.unwrap_or(fallback_cell));
            return;
        }
        if button != MouseButton::Left {
            return;
        }
        self.handle_local_selection_release();
    }

    /// Escape/panel changes cancel the preview, but keep pointer capture until
    /// the primary release so it cannot leak into terminal mouse reporting.
    pub(crate) fn cancel_tab_drag(&mut self) -> bool {
        let cancelled = self.tab_drag.cancel();
        if cancelled {
            self.request_redraw();
        }
        cancelled
    }

    /// Single click on empty titlebar chrome starts a native window drag;
    /// double-click toggles native macOS zoom (`set_maximized`, which maps
    /// to `zoom:`). Empty chrome only: tabs, the `+` button and the traffic
    /// lights are excluded by `is_titlebar_drag`. Compiled everywhere so
    /// Linux CI type-checks it; only called on macOS.
    pub(super) fn handle_titlebar_press(&mut self, button: MouseButton) {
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
        let bar_h = crate::app::tab::bar_height_points(self.tabs.len(), &self.config.tabbar);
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
}
