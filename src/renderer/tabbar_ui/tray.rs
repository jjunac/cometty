//! Background-tab tray badge and drop-down popover widget.

use crate::config::TabbarConfig;
use crate::tabbar::{self, AttentionMode, BackgroundTabLabel, StripTarget};
use crate::theme::Theme;

use super::{
    TabbarOutput, TabbarUi, TabbarView, badge_items, coords, glow_color, paint_arrow, paint_badges,
    paint_glow_outline, status_dot_color,
};

struct BackgroundRow<'a> {
    tab: &'a BackgroundTabLabel,
    peeking: bool,
    /// Attention glow intensity (0 = none).
    glow: f32,
}

impl TabbarUi {
    /// Tray badge: count + running/finished state dot. Non-focusable, so it
    /// never takes keyboard ownership from the terminal.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_tray(
        &mut self,
        ui: &egui::Ui,
        tray: [f32; 4],
        view: &TabbarView<'_>,
        config: &TabbarConfig,
        theme: Theme,
        font: &egui::FontId,
        suppress_clicks: bool,
        out: &mut TabbarOutput,
    ) {
        let rect =
            egui::Rect::from_min_size(egui::pos2(tray[0], tray[1]), egui::vec2(tray[2], tray[3]));
        let response = ui.interact(rect, egui::Id::new("background_tray"), egui::Sense::CLICK);
        self.record(StripTarget::BackgroundTray, rect, ui.clip_rect());
        let radius = egui::CornerRadius::same(config.corner_radius_tab);
        let fill = theme.tab_active_bg.as_egui_color();
        let painter = ui.painter();
        let background = if view.peeking.is_some() || view.popover_open {
            fill
        } else if response.hovered() {
            fill.gamma_multiply(0.65)
        } else {
            fill.gamma_multiply(0.35)
        };
        painter.rect_filled(rect, radius, background);
        painter.rect_stroke(
            rect,
            radius,
            egui::Stroke::new(1.0, theme.tab_border.as_egui_color()),
            egui::StrokeKind::Inside,
        );
        // A parked tab that wants attention lights the tray, which is all
        // the strip shows of it.
        let glow = view
            .background
            .iter()
            .filter_map(|tab| {
                let started = tab.glow?;
                let mode = AttentionMode::from_config(&config.attention);
                Some((tabbar::glow(started, view.now, mode).0, &tab.status))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((intensity, status)) = glow.filter(|(intensity, _)| *intensity > 0.0) {
            paint_glow_outline(painter, rect, radius, intensity, status, theme);
        }
        let attention = view
            .background
            .iter()
            .any(|tab| tab.attention || tab.status.blocked > 0);
        let running = view
            .background
            .iter()
            .any(|tab| tab.running || tab.status.working > 0);
        let dot = status_dot_color(attention, running, theme);
        painter.circle_filled(egui::pos2(rect.left() + 8.0, rect.center().y), 3.0, dot);
        painter.text(
            egui::pos2(rect.center().x + 4.0, rect.center().y),
            egui::Align2::CENTER_CENTER,
            view.background.len().to_string(),
            font.clone(),
            theme.foreground.as_egui_color(),
        );
        out.toggle_popover = response.clicked() && !suppress_clicks;
    }

    /// Drop-down list of parked tabs, anchored under the tray badge. Every
    /// control uses non-focusable click senses so the terminal keeps
    /// keyboard/IME ownership; the app closes the popover on outside
    /// presses and Escape.
    pub(super) fn show_popover(
        &mut self,
        ctx: &egui::Context,
        view: &TabbarView<'_>,
        config: &TabbarConfig,
        theme: Theme,
        out: &mut TabbarOutput,
    ) {
        let Some(tray) = tabbar::tray_rect(view.width, view.background.len(), config) else {
            return;
        };
        let anchor = egui::pos2(tray[0] + tray[2], view.height + 6.0);
        let area = egui::Area::new(egui::Id::new("background-tabs"))
            // Above the foreground tab strip and scrollbar chrome: the
            // popover overlaps the scrollbar's right edge.
            .order(egui::Order::Tooltip)
            .fixed_pos(anchor)
            .pivot(egui::Align2::RIGHT_TOP)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(260.0);
                    egui::ScrollArea::vertical()
                        .id_salt("background-tabs-scroll")
                        .max_height(320.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            self.paint_popover_rows(ui, view, config, theme, out);
                        });
                });
            });
        self.popover_rect = Some(coords(area.response.rect));
    }

    fn paint_popover_rows(
        &mut self,
        ui: &mut egui::Ui,
        view: &TabbarView<'_>,
        config: &TabbarConfig,
        theme: Theme,
        out: &mut TabbarOutput,
    ) {
        let font = egui::TextStyle::Body.resolve(ui.style());
        self.prepare_title_cache(&font);
        let mode = AttentionMode::from_config(&config.attention);
        for tab in view.background {
            let glow = tab
                .glow
                .map_or(0.0, |started| tabbar::glow(started, view.now, mode).0);
            self.paint_background_row(
                ui,
                BackgroundRow {
                    tab,
                    peeking: view.peeking == Some(tab.id),
                    glow,
                },
                theme,
                &font,
                out,
            );
        }
    }

    fn paint_background_row(
        &mut self,
        ui: &mut egui::Ui,
        row: BackgroundRow<'_>,
        theme: Theme,
        font: &egui::FontId,
        out: &mut TabbarOutput,
    ) {
        let BackgroundRow { tab, peeking, glow } = row;
        let row_h = 26.0;
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, row_h), egui::Sense::hover());
        let response = ui.interact(rect, egui::Id::new(("bg-tab", tab.id)), egui::Sense::CLICK);
        let close = egui::Rect::from_min_size(
            egui::pos2(rect.right() - 20.0, rect.top()),
            egui::vec2(20.0, row_h),
        );
        let unpark = egui::Rect::from_min_size(
            egui::pos2(rect.right() - 40.0, rect.top()),
            egui::vec2(20.0, row_h),
        );
        let row_body = egui::Rect::from_min_max(rect.min, egui::pos2(unpark.left(), rect.bottom()));
        let clipped_body = row_body.intersect(ui.clip_rect());
        if clipped_body.is_positive() {
            self.popover_rows.push((tab.id, coords(clipped_body)));
        }
        let close_response = ui.interact(
            close,
            egui::Id::new(("bg-tab-close", tab.id)),
            egui::Sense::CLICK,
        );
        let unpark_response = ui.interact(
            unpark,
            egui::Id::new(("bg-tab-unpark", tab.id)),
            egui::Sense::CLICK,
        );
        let hovered = response.hovered() || close_response.hovered() || unpark_response.hovered();
        let fill = theme.tab_active_bg.as_egui_color();
        let painter = ui.painter();
        let radius = egui::CornerRadius::same(4);
        if peeking {
            painter.rect_filled(rect, radius, fill.gamma_multiply(0.8));
        } else if hovered {
            painter.rect_filled(rect, radius, fill.gamma_multiply(0.4));
        }
        if glow > 0.0 {
            painter.rect_filled(
                egui::Rect::from_min_size(rect.min, egui::vec2(3.0, row_h)),
                egui::CornerRadius::same(2),
                glow_color(&tab.status, theme).gamma_multiply(glow),
            );
        }
        let dot = status_dot_color(
            tab.attention || tab.status.blocked > 0,
            tab.running || tab.status.working > 0,
            theme,
        );
        painter.circle_filled(egui::pos2(rect.left() + 10.0, rect.center().y), 3.0, dot);
        let mut max_title = (rect.width() - 58.0).max(0.0);
        let mut measure = |text: &str| self.measure_text(painter, font, text);
        let badges = badge_items(&tab.status, &mut measure);
        let widths: Vec<f32> = badges.iter().map(|(_, _, w)| *w).collect();
        let (kept, badge_w) = tabbar::fit_badges(&widths, max_title);
        // The title budget already reaches the unpark box; keep clear of it.
        if kept > 0 {
            max_title = (max_title - badge_w - 4.0).max(0.0);
        }
        let title = tabbar::fit_title(&tab.title, max_title, &mut measure);
        let title_w = measure(&title);
        let fg = theme.foreground.as_egui_color();
        let text_color = if peeking || hovered {
            fg
        } else {
            fg.gamma_multiply(0.75)
        };
        painter.text(
            egui::pos2(rect.left() + 20.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            title,
            font.clone(),
            text_color,
        );
        // Right after the title text.
        paint_badges(
            painter,
            &badges,
            kept,
            rect.left() + 20.0 + title_w + tabbar::BADGE_ITEM_GAP,
            rect.center().y,
            font,
            theme,
            text_color,
        );
        let dim = fg.gamma_multiply(0.55);
        let arrow_color = if unpark_response.hovered() { fg } else { dim };
        paint_arrow(painter, unpark.center(), true, arrow_color);
        painter.text(
            close.center(),
            egui::Align2::CENTER_CENTER,
            "×",
            font.clone(),
            if close_response.hovered() { fg } else { dim },
        );
        if close_response.clicked() {
            out.close_tab = Some(tab.id);
        } else if unpark_response.clicked() {
            out.unpark_tab = Some(tab.id);
        } else if response.clicked() {
            out.peek_tab = Some(tab.id);
        }
    }
}
