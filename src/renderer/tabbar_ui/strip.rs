//! Foreground tab strip layout, tab cells, drag preview, and `+` button.

use std::time::{Duration, Instant};

use crate::config::TabbarConfig;
use crate::tabbar::{self, AttentionMode, DragLayout, StripTarget, TabDrag, TabLabel};
use crate::theme::Theme;

use super::{
    TabbarOutput, TabbarUi, TabbarView, badge_items, coords, paint_arrow, paint_badges,
    paint_glow_outline,
};

struct TabCell<'a> {
    tab: &'a TabLabel,
    rect: egui::Rect,
    index: usize,
    active: bool,
    single: bool,
    dragging: bool,
    menu_target: bool,
}

struct TabStyle<'a> {
    config: &'a TabbarConfig,
    theme: Theme,
    font: egui::FontId,
    clip: egui::Rect,
    suppress_clicks: bool,
    menu_open: bool,
    count: usize,
    active: Option<usize>,
    now: Instant,
    attention: AttentionMode,
}

struct StripContext<'a> {
    view: &'a TabbarView<'a>,
    config: &'a TabbarConfig,
    theme: Theme,
    font: &'a egui::FontId,
    attention: AttentionMode,
    suppress_clicks: bool,
}

#[derive(Clone, Copy)]
struct TabContainer {
    rect: egui::Rect,
    width: f32,
    height: f32,
    tab_w: f32,
    layout: DragLayout,
}

struct TabControls {
    close: egui::Rect,
    park: egui::Rect,
    single: bool,
    hovered: bool,
    close_hovered: bool,
    park_hovered: bool,
}

fn schedule_glow_repaint(ctx: &egui::Context, view: &TabbarView<'_>, attention: AttentionMode) {
    // A pulsing glow (strip or tray) needs frames until it settles;
    // a settled or static glow needs none.
    let glow_next = view
        .tabs
        .iter()
        .filter_map(|tab| tab.glow)
        .chain(view.background.iter().filter_map(|tab| tab.glow))
        .map(|started| tabbar::glow(started, view.now, attention).1)
        .min()
        .unwrap_or(Duration::MAX);
    if glow_next != Duration::MAX {
        ctx.request_repaint_after(glow_next);
    }
}

fn paint_tab_chrome(
    painter: &egui::Painter,
    cell: &TabCell<'_>,
    style: &TabStyle<'_>,
    hovered: bool,
) {
    let bg = style.theme.tab_active_bg.as_egui_color();
    let border = style.theme.tab_border.as_egui_color();
    let pill = cell.rect.shrink2(egui::vec2(
        tabbar::TAB_PILL_INSET_X,
        tabbar::TAB_PILL_INSET_Y,
    ));
    let radius = egui::CornerRadius::same(style.config.corner_radius_tab);
    if cell.active {
        painter.rect_filled(pill, radius, bg);
        painter.rect_stroke(
            pill,
            radius,
            egui::Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
    } else if !cell.single && (hovered || cell.menu_target) {
        painter.rect_filled(pill, radius, bg.gamma_multiply(0.45));
    } else if !cell.single
        && !style.suppress_clicks
        && cell.index + 1 < style.count
        && style.active != Some(cell.index + 1)
    {
        painter.line_segment(
            [
                egui::pos2(cell.rect.right(), pill.top() + 4.0),
                egui::pos2(cell.rect.right(), pill.bottom() - 4.0),
            ],
            egui::Stroke::new(1.0, border.gamma_multiply(0.5)),
        );
    }
    // Attention glow: an accent outline with a soft halo, breathing
    // during the pulse and steady afterwards (no frames once settled).
    if let Some(started) = cell.tab.glow {
        let (intensity, _) = tabbar::glow(started, style.now, style.attention);
        if intensity > 0.0 {
            paint_glow_outline(
                painter,
                pill,
                radius,
                intensity,
                &cell.tab.status,
                style.theme,
            );
        }
    }
}

fn paint_tab_controls(painter: &egui::Painter, controls: &TabControls, style: &TabStyle<'_>) {
    if style.suppress_clicks || !controls.hovered {
        return;
    }
    let fg = style.theme.foreground.as_egui_color();
    let dim = fg.gamma_multiply(0.55);
    let border = style.theme.tab_border.as_egui_color();
    if !controls.single {
        // The hit box starts with a leading margin; centre in the rest.
        let glyph = controls.close.center() + egui::vec2(tabbar::TAB_CLOSE_LEAD / 2.0, 0.0);
        if controls.close_hovered {
            painter.circle_filled(glyph, 8.0, border.gamma_multiply(0.6));
        }
        painter.text(
            glyph,
            egui::Align2::CENTER_CENTER,
            "×",
            style.font.clone(),
            if controls.close_hovered { fg } else { dim },
        );
    }
    if controls.park_hovered {
        painter.circle_filled(controls.park.center(), 8.0, border.gamma_multiply(0.6));
    }
    paint_arrow(
        painter,
        controls.park.center(),
        false,
        if controls.park_hovered { fg } else { dim },
    );
}

impl TabbarUi {
    pub(crate) fn show(
        &mut self,
        ctx: &egui::Context,
        view: TabbarView<'_>,
        drag: &mut TabDrag,
        config: &TabbarConfig,
        theme: Theme,
    ) -> TabbarOutput {
        self.clear();
        drag.retain_source(
            view.tabs.len() > 1 && view.tabs.iter().any(|tab| Some(tab.id) == drag.source()),
        );
        let mut out = TabbarOutput::default();
        if view.height <= 0.0 || view.tabs.is_empty() {
            drag.finish_frame();
            return out;
        }
        let tray = tabbar::tray_rect(view.width, view.background.len(), config);
        let suppress_clicks = drag.suppress_clicks();
        let attention = AttentionMode::from_config(&config.attention);
        schedule_glow_repaint(ctx, &view, attention);
        egui::Area::new(egui::Id::new("tabbar"))
            .fixed_pos(egui::Pos2::ZERO)
            .movable(false)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let font = egui::TextStyle::Body.resolve(ui.style());
                let strip = StripContext {
                    view: &view,
                    config,
                    theme,
                    font: &font,
                    attention,
                    suppress_clicks,
                };
                self.paint_strip_area(ui, &strip, tray, drag, &mut out);
            });
        if view.popover_open && !view.background.is_empty() && view.height > 0.0 {
            self.show_popover(ctx, &view, config, theme, &mut out);
        }
        if let Some(menu) = view.context_menu.as_ref()
            && view.height > 0.0
        {
            self.show_context_menu(ctx, &view, menu, theme, &mut out);
        }
        if let Some(card) = view.hover_card.as_ref()
            && view.height > 0.0
            && view.context_menu.is_none()
            && !drag.dragging()
        {
            self.show_hover_card(ctx, &view, card, theme);
        }
        if drag.dragging() && drag.captures_pointer() {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        drag.finish_frame();
        out
    }

    fn paint_strip_area(
        &mut self,
        ui: &mut egui::Ui,
        strip: &StripContext<'_>,
        tray: Option<[f32; 4]>,
        drag: &mut TabDrag,
        out: &mut TabbarOutput,
    ) {
        let view = strip.view;
        let config = strip.config;
        let theme = strip.theme;
        ui.set_width(view.width);
        ui.set_height(view.height);
        ui.painter().rect_filled(
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(view.width, view.height)),
            0.0,
            theme.background.as_egui_color(),
        );
        let container_w = tabbar::container_width_points(view.width, view.background.len(), config);
        let container_h = (view.height - config.inset_y * 2.0).max(1.0);
        let container = egui::Rect::from_min_size(
            egui::pos2(tabbar::leading_inset_points(config), config.inset_y),
            egui::vec2(container_w, container_h),
        );
        let tab_w = tabbar::tab_width(container_w, view.tabs.len(), config);
        self.prepare_title_cache(strip.font);
        let layout = DragLayout {
            viewport: coords(container),
            left: container.left() - self.scroll_offset,
            width: tab_w,
            count: view.tabs.len(),
        };
        let next_offset = drag.scroll_offset(
            layout,
            self.scroll_offset,
            ui.ctx().input(|input| input.stable_dt),
        );
        if next_offset != self.scroll_offset {
            self.scroll_offset = next_offset;
            // Only a live edge drag with scroll room schedules frames.
            // No permanent polling or animation remains after release.
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
        if container_w > 0.0 {
            self.paint_tab_container(
                ui,
                strip,
                TabContainer {
                    rect: container,
                    width: container_w,
                    height: container_h,
                    tab_w,
                    layout,
                },
                drag,
                out,
            );
        }
        out.new_tab = self.paint_new_tab_button(ui, strip);
        if let Some(tray) = tray {
            self.paint_tray(
                ui,
                tray,
                view,
                config,
                theme,
                strip.font,
                strip.suppress_clicks,
                out,
            );
        }
    }

    fn paint_tab_container(
        &mut self,
        ui: &mut egui::Ui,
        strip: &StripContext<'_>,
        container: TabContainer,
        drag: &mut TabDrag,
        out: &mut TabbarOutput,
    ) {
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(container.rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                let scroll = egui::ScrollArea::horizontal()
                    .id_salt("tabs")
                    .max_width(container.width)
                    .max_height(container.height)
                    .auto_shrink([false, false])
                    // The pointer reorders tabs, never drags the
                    // scroll area. Wheel/trackpad scrolling remains.
                    .scroll_source(egui::scroll_area::ScrollSource::MOUSE_WHEEL)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .horizontal_scroll_offset(self.scroll_offset)
                    .show(ui, |ui| {
                        self.paint_tab_rows(ui, strip, container, drag, out);
                    });
                self.scroll_offset = scroll.state.offset.x;
            },
        );
        let painter = ui.painter();
        painter.rect_stroke(
            container.rect,
            egui::CornerRadius::same(strip.config.corner_radius_bar),
            egui::Stroke::new(
                2.0 / painter.pixels_per_point(),
                strip.theme.tab_border.as_egui_color().gamma_multiply(0.5),
            ),
            egui::StrokeKind::Inside,
        );
    }

    fn paint_tab_rows(
        &mut self,
        ui: &mut egui::Ui,
        strip: &StripContext<'_>,
        container: TabContainer,
        drag: &mut TabDrag,
        out: &mut TabbarOutput,
    ) {
        let view = strip.view;
        let (_, content) = ui.allocate_space(egui::vec2(
            container.tab_w * view.tabs.len() as f32,
            container.height,
        ));
        let clip = container.rect.intersect(ui.clip_rect());
        ui.set_clip_rect(clip);
        let layout = DragLayout {
            viewport: coords(clip),
            left: content.left(),
            ..container.layout
        };
        let source = view
            .tabs
            .iter()
            .position(|tab| Some(tab.id) == drag.source());
        let preview = source.and_then(|_| drag.preview(layout));
        let style = TabStyle {
            config: strip.config,
            theme: strip.theme,
            font: strip.font.clone(),
            clip,
            suppress_clicks: strip.suppress_clicks,
            menu_open: view.context_menu.is_some(),
            count: view.tabs.len(),
            active: view.active,
            now: view.now,
            attention: strip.attention,
        };
        let menu_tab_id = view.context_menu.as_ref().map(|menu| menu.tab_id);
        for (i, tab) in view.tabs.iter().enumerate() {
            if preview.is_some() && source == Some(i) {
                continue;
            }
            let slot = match (source, preview) {
                (Some(from), Some(preview)) => tabbar::index_after_move(i, from, preview.to),
                _ => i,
            };
            self.paint_tab(
                ui,
                TabCell {
                    tab,
                    rect: egui::Rect::from_min_size(
                        egui::pos2(
                            content.left() + slot as f32 * container.tab_w,
                            content.top(),
                        ),
                        egui::vec2(container.tab_w, container.height),
                    ),
                    index: i,
                    active: view.active == Some(i),
                    single: view.tabs.len() == 1,
                    dragging: false,
                    menu_target: menu_tab_id == Some(tab.id),
                },
                &style,
                out,
            );
        }
        // Paint the grabbed tab last, above its neighbours, but still clipped
        // to the strip.
        if let (Some(from), Some(preview)) = (source, preview) {
            self.paint_tab(
                ui,
                TabCell {
                    tab: &view.tabs[from],
                    rect: egui::Rect::from_min_size(
                        egui::pos2(preview.left, content.top()),
                        egui::vec2(container.tab_w, container.height),
                    ),
                    index: from,
                    active: true,
                    single: false,
                    dragging: true,
                    menu_target: false,
                },
                &style,
                out,
            );
            out.reordered_tab = drag.drop_action(layout, from);
        }
    }

    fn paint_new_tab_button(&mut self, ui: &egui::Ui, strip: &StripContext<'_>) -> bool {
        let p = tabbar::plus_rect(strip.view.width, strip.view.background.len(), strip.config);
        let rect = egui::Rect::from_min_size(egui::pos2(p[0], p[1]), egui::vec2(p[2], p[3]));
        let response = ui.interact(rect, egui::Id::new("new_tab"), egui::Sense::CLICK);
        self.record(StripTarget::NewTab, rect, ui.clip_rect());
        let fg = strip.theme.foreground.as_egui_color();
        let painter = ui.painter();
        painter.circle_filled(
            rect.center(),
            strip.config.plus_diameter * 0.5 - 1.0,
            if response.hovered() {
                strip.theme.tab_active_bg.as_egui_color()
            } else {
                strip.theme.background.as_egui_color()
            },
        );
        painter.circle_stroke(
            rect.center(),
            strip.config.plus_diameter * 0.5 - 1.0,
            egui::Stroke::new(1.0, strip.theme.tab_border.as_egui_color()),
        );
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "+",
            strip.font.clone(),
            if response.hovered() {
                fg
            } else {
                fg.gamma_multiply(0.55)
            },
        );
        response.clicked() && !strip.suppress_clicks
    }

    fn paint_tab(
        &mut self,
        ui: &mut egui::Ui,
        cell: TabCell<'_>,
        style: &TabStyle<'_>,
        out: &mut TabbarOutput,
    ) {
        let TabCell {
            tab,
            rect,
            single,
            dragging,
            ..
        } = cell;
        let config = style.config;
        let ch = tabbar::close_hit(rect.left(), rect.height(), config);
        let close = egui::Rect::from_min_size(
            rect.min,
            egui::vec2(
                if single {
                    tabbar::SINGLE_TAB_PARK_LEAD.min(rect.width())
                } else {
                    ch[2].clamp(0.0, rect.width())
                },
                ch[3],
            ),
        );
        let ph = tabbar::park_hit(close.right(), rect.right() - close.right(), rect.height());
        let park =
            egui::Rect::from_min_size(egui::pos2(ph[0], rect.top()), egui::vec2(ph[2], ph[3]));
        let body = egui::Rect::from_min_max(egui::pos2(park.right(), rect.top()), rect.max);
        // Explicit stable IDs and disjoint hit regions: a press on × or ↓
        // can never become a tab drag, even while the icons are hidden.
        let response = ui.interact(
            body,
            egui::Id::new(("tab", tab.id)),
            if single {
                egui::Sense::CLICK
            } else {
                egui::Sense::CLICK | egui::Sense::DRAG
            },
        );
        let close_response = (!single).then(|| {
            ui.interact(
                close,
                egui::Id::new(("tab-close", tab.id)),
                egui::Sense::CLICK,
            )
        });
        let park_response = ui.interact(
            park,
            egui::Id::new(("tab-park", tab.id)),
            egui::Sense::CLICK,
        );
        self.rects.push((tab.id, coords(rect)));
        self.record(StripTarget::Tab(tab.id), rect, style.clip);
        if !single && !dragging {
            self.record(StripTarget::Close(tab.id), close, style.clip);
        }
        if !dragging {
            self.record(StripTarget::Park(tab.id), park, style.clip);
        }
        let close_hovered = close_response.as_ref().is_some_and(|r| r.hovered());
        let park_hovered = park_response.hovered();
        let hovered = response.hovered() || close_hovered || park_hovered;
        let painter = ui.painter().with_clip_rect(style.clip);
        paint_tab_chrome(&painter, &cell, style, hovered);
        self.paint_tab_label(&painter, &cell, body, style, hovered);
        paint_tab_controls(
            &painter,
            &TabControls {
                close,
                park,
                single,
                hovered,
                close_hovered,
                park_hovered,
            },
            style,
        );
        if !style.suppress_clicks {
            if close_response.is_some_and(|r| r.clicked()) {
                out.close_tab = Some(tab.id);
            } else if park_response.clicked() {
                out.park_tab = Some(tab.id);
            } else if response.clicked() {
                out.selected_tab = Some(tab.id);
            }
            if !style.menu_open {
                park_response.on_hover_text("Send to background");
            }
        }
    }

    fn paint_tab_label(
        &mut self,
        painter: &egui::Painter,
        cell: &TabCell<'_>,
        body: egui::Rect,
        style: &TabStyle<'_>,
        hovered: bool,
    ) {
        let config = style.config;
        let rect = cell.rect;
        let fg = style.theme.foreground.as_egui_color();
        let dim = fg.gamma_multiply(0.55);
        let mut shortcut = (!cell.single)
            .then(|| tabbar::shortcut_label(cell.index))
            .flatten();
        let mut max_title = if cell.single {
            tabbar::single_tab_title_max_width(rect.width(), config)
        } else {
            tabbar::title_max_width(rect.width(), shortcut.is_some(), config)
        };
        let mut measure = |text: &str| self.measure_text(painter, &style.font, text);
        // Both left controls need their own space. On narrow tabs omit the
        // shortcut hint rather than losing even the title's ellipsis.
        if shortcut.is_some() && max_title < measure("…") {
            shortcut = None;
            max_title = tabbar::title_max_width(rect.width(), false, config);
        }
        // Status badge right of the title; items drop on narrow tabs before
        // the title would lose its ellipsis.
        let badges = badge_items(&cell.tab.status, &mut measure);
        let widths: Vec<f32> = badges.iter().map(|(_, _, w)| *w).collect();
        let (kept, badge_w) = tabbar::fit_badges(&widths, max_title);
        let title = tabbar::fit_title(&cell.tab.title, max_title - badge_w, &mut measure);
        // Title and badge are centred together, the badge right after the
        // text; without a badge this is the usual centred title.
        let (title_x, badge_x) = tabbar::title_badge_layout(
            body.left() + config.gap,
            max_title,
            measure(&title),
            badge_w,
        );
        let text_color = if cell.active || hovered || cell.menu_target {
            fg
        } else {
            dim
        };
        painter.text(
            egui::pos2(title_x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            title,
            style.font.clone(),
            text_color,
        );
        paint_badges(
            painter,
            &badges,
            kept,
            badge_x,
            rect.center().y,
            &style.font,
            style.theme,
            text_color,
        );
        if let Some(shortcut) = shortcut {
            painter.text(
                egui::pos2(rect.right() - 8.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                shortcut,
                style.font.clone(),
                dim,
            );
        }
    }
}
