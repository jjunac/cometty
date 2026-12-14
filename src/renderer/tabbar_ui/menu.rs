//! Right-click tab context menu widget.

use crate::pane_icon::{self, PaneIcon};
use crate::tabbar::{self, TabContextAction, TabContextMenuView};
use crate::theme::Theme;

use super::{TabbarOutput, TabbarUi, TabbarView, coords};

struct MenuItem<'a> {
    key: &'static str,
    label: &'a str,
    shortcut: Option<&'a str>,
    enabled: bool,
    action: TabContextAction,
    /// Glyph drawn in the left gutter; labels stay aligned either way.
    icon: Option<PaneIcon>,
}

impl TabbarUi {
    /// Right-click context menu for one foreground tab. Every control uses
    /// non-focusable `Sense::CLICK` so the terminal keeps keyboard/IME
    /// ownership and clicks on disabled rows or separators never leak to the
    /// strip underneath.
    pub(super) fn show_context_menu(
        &mut self,
        ctx: &egui::Context,
        view: &TabbarView<'_>,
        menu: &TabContextMenuView,
        theme: Theme,
        out: &mut TabbarOutput,
    ) {
        let menu_w = tabbar::CONTEXT_MENU_WIDTH
            .min((view.width - 2.0 * tabbar::CONTEXT_MENU_MARGIN).max(120.0));
        // 10 rows + 4 separators + vertical popup padding.
        let est_h =
            10.0 * tabbar::CONTEXT_MENU_ROW_HEIGHT + 4.0 * tabbar::CONTEXT_MENU_SEP_HEIGHT + 16.0;
        let anchor = tabbar::context_menu_pos(
            menu.pos,
            [view.width, view.screen_height],
            [menu_w + 16.0, est_h],
        );
        let bounds = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(view.width.max(1.0), view.screen_height.max(1.0)),
        );
        let area = egui::Area::new(egui::Id::new("tab-context-menu"))
            .order(egui::Order::Tooltip)
            .fixed_pos(egui::pos2(anchor[0], anchor[1]))
            .movable(false)
            .constrain_to(bounds)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::symmetric(4, 4))
                    .show(ui, |ui| {
                        ui.set_width(menu_w);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        Self::paint_menu_contents(ui, menu, theme, out);
                    });
            });
        self.menu_rect = Some(coords(area.response.rect));
    }

    fn paint_menu_contents(
        ui: &mut egui::Ui,
        menu: &TabContextMenuView,
        theme: Theme,
        out: &mut TabbarOutput,
    ) {
        let id = menu.tab_id;
        let font = egui::TextStyle::Body.resolve(ui.style());
        Self::paint_menu_item(
            ui,
            MenuItem {
                key: "duplicate",
                label: "Duplicate Tab",
                shortcut: None,
                enabled: true,
                action: TabContextAction::Duplicate(id),
                icon: None,
            },
            theme,
            &font,
            out,
        );
        Self::paint_menu_item(
            ui,
            MenuItem {
                key: "park",
                label: "Send to Background",
                shortcut: menu.park_shortcut.as_deref(),
                enabled: true,
                action: TabContextAction::Park(id),
                icon: None,
            },
            theme,
            &font,
            out,
        );
        Self::paint_menu_separator(ui, theme);
        Self::paint_menu_item(
            ui,
            MenuItem {
                key: "split-right",
                label: "Split Right",
                shortcut: None,
                enabled: menu.can_split_right,
                action: TabContextAction::SplitRight(id),
                icon: Some(PaneIcon::SplitRight),
            },
            theme,
            &font,
            out,
        );
        Self::paint_menu_item(
            ui,
            MenuItem {
                key: "split-down",
                label: "Split Down",
                shortcut: None,
                enabled: menu.can_split_down,
                action: TabContextAction::SplitDown(id),
                icon: Some(PaneIcon::SplitDown),
            },
            theme,
            &font,
            out,
        );
        Self::paint_menu_separator(ui, theme);
        Self::paint_menu_item(
            ui,
            MenuItem {
                key: "move-left",
                label: "Move Left",
                shortcut: None,
                enabled: menu.can_move_left,
                action: TabContextAction::MoveLeft(id),
                icon: None,
            },
            theme,
            &font,
            out,
        );
        Self::paint_menu_item(
            ui,
            MenuItem {
                key: "move-right",
                label: "Move Right",
                shortcut: None,
                enabled: menu.can_move_right,
                action: TabContextAction::MoveRight(id),
                icon: None,
            },
            theme,
            &font,
            out,
        );
        Self::paint_menu_separator(ui, theme);
        Self::paint_menu_item(
            ui,
            MenuItem {
                key: "copy-path",
                label: "Copy Path",
                shortcut: None,
                enabled: menu.has_path,
                action: TabContextAction::CopyPath(id),
                icon: None,
            },
            theme,
            &font,
            out,
        );
        Self::paint_menu_separator(ui, theme);
        Self::paint_menu_item(
            ui,
            MenuItem {
                key: "close",
                label: "Close Tab",
                shortcut: None,
                enabled: true,
                action: TabContextAction::Close(id),
                icon: None,
            },
            theme,
            &font,
            out,
        );
        Self::paint_menu_item(
            ui,
            MenuItem {
                key: "close-others",
                label: "Close Other Tabs",
                shortcut: None,
                enabled: menu.can_close_others,
                action: TabContextAction::CloseOthers(id),
                icon: None,
            },
            theme,
            &font,
            out,
        );
        Self::paint_menu_item(
            ui,
            MenuItem {
                key: "close-right",
                label: "Close Tabs to the Right",
                shortcut: None,
                enabled: menu.can_close_right,
                action: TabContextAction::CloseToRight(id),
                icon: None,
            },
            theme,
            &font,
            out,
        );
    }

    fn paint_menu_item(
        ui: &mut egui::Ui,
        item: MenuItem<'_>,
        theme: Theme,
        font: &egui::FontId,
        out: &mut TabbarOutput,
    ) {
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(width, tabbar::CONTEXT_MENU_ROW_HEIGHT),
            egui::Sense::hover(),
        );
        let response = ui.interact(
            rect,
            egui::Id::new(("tab-context-item", item.key)),
            egui::Sense::CLICK,
        );
        let fg = theme.foreground.as_egui_color();
        let painter = ui.painter();
        if item.enabled && response.hovered() {
            painter.rect_filled(
                rect,
                egui::CornerRadius::same(4),
                theme.tab_active_bg.as_egui_color().gamma_multiply(0.6),
            );
        }
        let text_color = if item.enabled {
            fg
        } else {
            fg.gamma_multiply(0.35)
        };
        if let Some(icon) = item.icon {
            let side = tabbar::CONTEXT_MENU_ICON_SIZE;
            let origin = egui::pos2(rect.left() + 10.0, rect.center().y - side / 2.0);
            let scale = side / pane_icon::GRID;
            for [x0, y0, x1, y1] in icon.rects() {
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        origin + egui::vec2(x0 * scale, y0 * scale),
                        origin + egui::vec2(x1 * scale, y1 * scale),
                    ),
                    0.0,
                    text_color,
                );
            }
        }
        painter.text(
            egui::pos2(
                rect.left() + 10.0 + tabbar::CONTEXT_MENU_ICON_GUTTER,
                rect.center().y,
            ),
            egui::Align2::LEFT_CENTER,
            item.label,
            font.clone(),
            text_color,
        );
        if let Some(shortcut) = item.shortcut {
            painter.text(
                egui::pos2(rect.right() - 10.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                shortcut,
                font.clone(),
                if item.enabled {
                    fg.gamma_multiply(0.5)
                } else {
                    fg.gamma_multiply(0.25)
                },
            );
        }
        if item.enabled && response.clicked() {
            out.context_action = Some(item.action);
        }
    }

    fn paint_menu_separator(ui: &mut egui::Ui, theme: Theme) {
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(width, tabbar::CONTEXT_MENU_SEP_HEIGHT),
            egui::Sense::CLICK,
        );
        let y = rect.center().y;
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + 8.0, y),
                egui::pos2(rect.right() - 8.0, y),
            ],
            egui::Stroke::new(1.0, theme.tab_border.as_egui_color().gamma_multiply(0.45)),
        );
    }
}
