//! Chrome-style hover card anchored below a strip tab or beside a popover row.

use crate::tabbar::{self, HoverAnchor, StripTarget, TabHoverCardView};
use crate::theme::Theme;

use super::{TabbarUi, TabbarView, coords, status_dot_color};

/// Font size (logical points) for the hover card's command, CPU, RAM, and
/// process-count details: larger than egui's 9 pt `TextStyle::Small`, while
/// remaining subordinate to the 13 pt bold title (`TextStyle::Body`).
pub(super) const HOVER_CARD_DETAIL_FONT_SIZE: f32 = 11.5;

fn paint_hover_card_body(ui: &mut egui::Ui, card: &TabHoverCardView, inner_w: f32, theme: Theme) {
    ui.set_width(inner_w);
    ui.set_max_width(inner_w);
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut detail_font = egui::TextStyle::Small.resolve(ui.style());
    detail_font.size = HOVER_CARD_DETAIL_FONT_SIZE;
    let fg = theme.foreground.as_egui_color();
    ui.add(
        egui::Label::new(egui::RichText::new(&card.title).strong().color(fg))
            .selectable(false)
            .wrap(),
    );
    if let Some(command) = card.command.as_deref() {
        paint_command_row(ui, command, card, &detail_font, theme);
    }
    if card.cpu_text.is_some() || card.ram_text.is_some() || card.process_count > 0 {
        paint_stats_row(ui, card, &detail_font, theme);
    }
}

fn paint_command_row(
    ui: &mut egui::Ui,
    command: &str,
    card: &TabHoverCardView,
    detail_font: &egui::FontId,
    theme: Theme,
) {
    ui.add_space(4.0);
    let line_h = ui.fonts_mut(|f| f.row_height(detail_font));
    let dot_color = status_dot_color(card.attention, card.running, theme);
    let fg = theme.foreground.as_egui_color();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (dot_rect, _) = ui.allocate_exact_size(egui::vec2(6.0, line_h), egui::Sense::hover());
        ui.painter()
            .circle_filled(dot_rect.center(), 3.0, dot_color);
        ui.add(
            egui::Label::new(
                egui::RichText::new(command)
                    .font(detail_font.clone())
                    .color(fg.gamma_multiply(0.75)),
            )
            .selectable(false)
            .wrap(),
        );
    });
}

fn paint_stats_row(
    ui: &mut egui::Ui,
    card: &TabHoverCardView,
    detail_font: &egui::FontId,
    theme: Theme,
) {
    ui.add_space(7.0);
    let (sep_rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().line_segment(
        [
            egui::pos2(sep_rect.left(), sep_rect.center().y),
            egui::pos2(sep_rect.right(), sep_rect.center().y),
        ],
        egui::Stroke::new(1.0, theme.tab_border.as_egui_color().gamma_multiply(0.45)),
    );
    ui.add_space(6.0);
    let fg = theme.foreground.as_egui_color();
    let label_color = fg.gamma_multiply(0.55);
    let cpu = card.cpu_text.as_deref().unwrap_or("—");
    let ram = card.ram_text.as_deref().unwrap_or("—");
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        paint_stat_pair(ui, "CPU", cpu, detail_font, label_color, fg);
        ui.add_space(10.0);
        paint_stat_pair(ui, "RAM", ram, detail_font, label_color, fg);
        if card.process_count > 1 {
            paint_process_count(ui, card, detail_font, fg);
        }
    });
}

fn paint_stat_pair(
    ui: &mut egui::Ui,
    label: &str,
    value: &str,
    font: &egui::FontId,
    label_color: egui::Color32,
    value_color: egui::Color32,
) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(label)
                .font(font.clone())
                .color(label_color),
        )
        .selectable(false),
    );
    ui.add(
        egui::Label::new(
            egui::RichText::new(value)
                .font(font.clone())
                .strong()
                .color(value_color),
        )
        .selectable(false),
    );
}

fn paint_process_count(
    ui: &mut egui::Ui,
    card: &TabHoverCardView,
    detail_font: &egui::FontId,
    fg: egui::Color32,
) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let procs = if card.truncated {
            format!("{}+ procs", card.process_count)
        } else {
            format!("{} procs", card.process_count)
        };
        ui.add(
            egui::Label::new(
                egui::RichText::new(procs)
                    .font(detail_font.clone())
                    .color(fg.gamma_multiply(0.5)),
            )
            .selectable(false),
        );
    });
}

impl TabbarUi {
    fn hover_card_anchor(
        &self,
        view: &TabbarView<'_>,
        card: &TabHoverCardView,
        outer_w: f32,
        est_h: f32,
    ) -> Option<[f32; 2]> {
        match card.anchor {
            HoverAnchor::Strip(id) => {
                if view.popover_open {
                    return None;
                }
                let (_, tab_rect) = self
                    .targets
                    .iter()
                    .find(|(target, _)| *target == StripTarget::Tab(id))?;
                Some(tabbar::hover_card_pos(
                    *tab_rect,
                    view.height,
                    [view.width, view.screen_height],
                    [outer_w, est_h],
                ))
            }
            HoverAnchor::Popover(id) => {
                if !view.popover_open {
                    return None;
                }
                let popover_rect = self.popover_rect?;
                let (_, row_rect) = self.popover_rows.iter().find(|(row_id, _)| *row_id == id)?;
                Some(tabbar::popover_hover_card_pos(
                    popover_rect,
                    *row_rect,
                    view.height,
                    [view.width, view.screen_height],
                    [outer_w, est_h],
                ))
            }
        }
    }

    /// Chrome-style hover card anchored below a foreground tab or beside a
    /// parked row in the background-tab popover. Non-interactable and
    /// non-focusable so pointer input and keyboard/IME ownership never change.
    pub(super) fn show_hover_card(
        &mut self,
        ctx: &egui::Context,
        view: &TabbarView<'_>,
        card: &TabHoverCardView,
        theme: Theme,
    ) {
        let margin_h = 12i8;
        let margin_v = 10i8;
        let stroke_w = 1.0;
        let pad_x = f32::from(margin_h) * 2.0 + stroke_w * 2.0;
        let outer_w =
            tabbar::HOVER_CARD_WIDTH.min((view.width - 2.0 * tabbar::HOVER_CARD_MARGIN).max(120.0));
        let inner_w = (outer_w - pad_x).max(80.0);
        let est_h = 96.0;
        let Some(anchor) = self.hover_card_anchor(view, card, outer_w, est_h) else {
            return;
        };
        let bounds = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(view.width.max(1.0), view.screen_height.max(1.0)),
        );
        let area = egui::Area::new(egui::Id::new("tab-hover-card"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .movable(false)
            .fixed_pos(egui::pos2(anchor[0], anchor[1]))
            .constrain_to(bounds)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .fill(theme.background.as_egui_color())
                    .stroke(egui::Stroke::new(
                        stroke_w,
                        theme.tab_border.as_egui_color(),
                    ))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(margin_h, margin_v))
                    .show(ui, |ui| {
                        paint_hover_card_body(ui, card, inner_w, theme);
                    });
            });
        self.hover_card_rect = Some(coords(area.response.rect));
    }
}
