//! Chrome hover tracking and pointer-motion repaint policy.

use crate::app::App;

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

impl App {
    /// Chrome element under physical `(x, y)`, judged like the last painted
    /// frame. Hit tests are explicit: egui's area rects cannot tell the grid
    /// from chrome, because the scrollbar area spans the window while shown.
    pub(super) fn chrome_hover_at(&self, x: f32, y: f32) -> ChromeHover {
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
    pub(super) fn update_chrome_hover(&mut self, pos: Option<(f32, f32)>) {
        let current = pos.map_or(ChromeHover::None, |(x, y)| self.chrome_hover_at(x, y));
        let previous = std::mem::replace(&mut self.chrome_hover, current);
        let hover_repaint = self.sync_tab_hover(pos);
        let using = self.tab_drag.captures_pointer()
            || self
                .renderer
                .as_ref()
                .is_some_and(|r| r.egui_is_using_pointer());
        if pointer_repaint(previous, current, using) || hover_repaint {
            self.request_redraw_for(crate::perf::Metric::RequestPointer);
        } else if let Some(r) = self.renderer.as_mut() {
            r.coalesce_pointer_motion();
        }
    }

    /// Update-notice element under the last known cursor position, as
    /// painted by the last egui pass.
    pub(super) fn update_notice_under_cursor(
        &self,
    ) -> Option<crate::renderer::update_ui::NoticeTarget> {
        let (x, y) = self.cursor_pos?;
        self.renderer.as_ref()?.update_notice_target(x, y)
    }
}
