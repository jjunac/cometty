//! Tab-strip widgets and drag preview. The gesture itself belongs to the app;
//! this module owns only egui layout, hit rects, scroll position and text widths.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::config::TabbarConfig;
use crate::pane_icon::{self, PaneIcon};
use crate::progstatus::StatusSummary;
use crate::tabbar::{
    self, AttentionMode, BackgroundTabLabel, BadgeKind, DragLayout, HoverAnchor, StripTarget,
    TabContextAction, TabContextMenuView, TabDrag, TabHoverCardView, TabLabel, TabMove,
};
use crate::theme::Theme;

#[derive(Default)]
pub(crate) struct TabbarOutput {
    pub selected_tab: Option<u64>,
    pub close_tab: Option<u64>,
    /// Strip `↓` clicked: park this foreground tab.
    pub park_tab: Option<u64>,
    pub new_tab: bool,
    pub reordered_tab: Option<TabMove>,
    /// Tray badge clicked: open/close the popover.
    pub toggle_popover: bool,
    /// Popover row clicked: peek this parked tab in place.
    pub peek_tab: Option<u64>,
    /// Popover `↑` clicked: move this parked tab back to the strip.
    pub unpark_tab: Option<u64>,
    /// Tab right-click context menu action chosen this frame.
    pub context_action: Option<TabContextAction>,
}

pub(crate) struct TabbarView<'a> {
    pub width: f32,
    pub height: f32,
    /// Full window height in logical points, for clamping popup menus.
    pub screen_height: f32,
    /// Foreground tabs only.
    pub tabs: &'a [TabLabel],
    /// Active foreground index; `None` while peeking a parked tab.
    pub active: Option<usize>,
    /// Parked tabs listed by the tray popover.
    pub background: &'a [BackgroundTabLabel],
    /// The parked tab currently shown in place.
    pub peeking: Option<u64>,
    pub popover_open: bool,
    /// Open tab right-click context menu, if any.
    pub context_menu: Option<TabContextMenuView>,
    /// Visible tab hover card (foreground strip tab or background-popover row).
    pub hover_card: Option<TabHoverCardView>,
    /// Frame time for the attention glow.
    pub now: Instant,
}

#[derive(Default)]
pub(crate) struct TabbarUi {
    targets: Vec<(StripTarget, [f32; 4])>,
    /// Unclipped tab rects preserve the grab point on partially visible tabs.
    rects: Vec<(u64, [f32; 4])>,
    scroll_offset: f32,
    title_widths: HashMap<String, f32>,
    title_font: Option<egui::FontId>,
    /// Painted popover rect (logical points) for pointer hit-testing.
    popover_rect: Option<[f32; 4]>,
    /// Clipped body rects of visible parked rows inside the popover (excluding
    /// the right-hand `↑` unpark and `×` close buttons), for hover tooltips.
    popover_rows: Vec<(u64, [f32; 4])>,
    /// Painted tab context menu rect (logical points) for pointer hit-testing.
    menu_rect: Option<[f32; 4]>,
    /// Painted hover card rect (logical points), inspected by tests.
    #[cfg_attr(not(test), allow(dead_code))]
    hover_card_rect: Option<[f32; 4]>,
}

struct TabCell<'a> {
    tab: &'a TabLabel,
    rect: egui::Rect,
    index: usize,
    active: bool,
    single: bool,
    dragging: bool,
    menu_target: bool,
}

struct MenuItem<'a> {
    key: &'static str,
    label: &'a str,
    shortcut: Option<&'a str>,
    enabled: bool,
    action: TabContextAction,
    /// Glyph drawn in the left gutter; labels stay aligned either way.
    icon: Option<PaneIcon>,
}

struct BackgroundRow<'a> {
    tab: &'a BackgroundTabLabel,
    peeking: bool,
    /// Attention glow intensity (0 = none).
    glow: f32,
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

/// Font size (logical points) for the hover card's command, CPU, RAM, and
/// process-count details: larger than egui's 9 pt `TextStyle::Small`, while
/// remaining subordinate to the 13 pt bold title (`TextStyle::Body`).
const HOVER_CARD_DETAIL_FONT_SIZE: f32 = 11.5;

fn coords(rect: egui::Rect) -> [f32; 4] {
    [rect.min.x, rect.min.y, rect.max.x, rect.max.y]
}

fn badge_color(kind: BadgeKind, theme: Theme) -> egui::Color32 {
    match kind {
        BadgeKind::Blocked => theme.palette[3],
        BadgeKind::Working => theme.palette[2],
        BadgeKind::Error => theme.palette[1],
        BadgeKind::Done => theme.palette[4],
        BadgeKind::Idle => theme.tab_border,
    }
    .as_egui_color()
}

/// Accent for a glowing tab: red when a program reported an error, else blue.
fn glow_color(status: &StatusSummary, theme: Theme) -> egui::Color32 {
    if status.error > 0 {
        theme.palette[1]
    } else {
        theme.palette[4]
    }
    .as_egui_color()
}

/// Status badge items for one tab: `(kind, count text, text width)`.
/// Allocates nothing for a tab without `OSC 7501` records.
fn badge_items(
    status: &StatusSummary,
    measure: &mut dyn FnMut(&str) -> f32,
) -> Vec<(BadgeKind, String, f32)> {
    tabbar::badges(status)
        .map(|(kind, count)| {
            let text = count.to_string();
            let width = measure(&text);
            (kind, text, width)
        })
        .collect()
}

/// One arc of the "running" icon with an arrowhead at its end; angles in
/// radians, clockwise on screen (egui's y points down).
fn paint_arrow_arc(
    painter: &egui::Painter,
    center: egui::Pos2,
    radius: f32,
    (from, to): (f32, f32),
    stroke: egui::Stroke,
) {
    const STEPS: usize = 10;
    let at = |angle: f32| center + radius * egui::vec2(angle.cos(), angle.sin());
    let points: Vec<egui::Pos2> = (0..=STEPS)
        .map(|i| at(from + (to - from) * i as f32 / STEPS as f32))
        .collect();
    painter.add(egui::Shape::line(points, stroke));
    // Arrowhead along the tangent at the arc's end.
    let end = at(to);
    let tangent = egui::vec2(-to.sin(), to.cos());
    let radial = egui::vec2(to.cos(), to.sin());
    painter.add(egui::Shape::convex_polygon(
        vec![
            end + tangent * 2.4,
            end - tangent * 0.6 + radial * 2.0,
            end - tangent * 0.6 - radial * 2.0,
        ],
        stroke.color,
        egui::Stroke::NONE,
    ));
}

/// The state icon for one badge item, `tabbar::BADGE_ICON` points square,
/// painted from strokes: bundled egui fonts lack reliable symbol glyphs.
/// Static, so a working badge never schedules frames.
fn paint_badge_icon(painter: &egui::Painter, kind: BadgeKind, center: egui::Pos2, theme: Theme) {
    let color = badge_color(kind, theme);
    let stroke = egui::Stroke::new(1.5, color);
    let r = tabbar::BADGE_ICON * 0.5;
    use std::f32::consts::PI;
    match kind {
        // Circling arrows: two arcs chasing each other.
        BadgeKind::Working => {
            for start in [-0.45 * PI, 0.55 * PI] {
                paint_arrow_arc(painter, center, r - 1.2, (start, start + 0.72 * PI), stroke);
            }
        }
        // `!` in a ring: waiting on the user.
        BadgeKind::Blocked => {
            painter.circle_stroke(center, r - 0.6, egui::Stroke::new(1.2, color));
            painter.line_segment(
                [
                    center + egui::vec2(0.0, -2.4),
                    center + egui::vec2(0.0, 0.6),
                ],
                egui::Stroke::new(1.4, color),
            );
            painter.circle_filled(center + egui::vec2(0.0, 2.3), 0.8, color);
        }
        BadgeKind::Done => {
            painter.add(egui::Shape::line(
                vec![
                    center + egui::vec2(-3.6, 0.2),
                    center + egui::vec2(-1.1, 2.7),
                    center + egui::vec2(3.6, -2.8),
                ],
                egui::Stroke::new(1.7, color),
            ));
        }
        BadgeKind::Error => {
            let d = 3.0;
            let stroke = egui::Stroke::new(1.7, color);
            painter.line_segment(
                [center + egui::vec2(-d, -d), center + egui::vec2(d, d)],
                stroke,
            );
            painter.line_segment(
                [center + egui::vec2(-d, d), center + egui::vec2(d, -d)],
                stroke,
            );
        }
        BadgeKind::Idle => {
            painter.circle_stroke(center, r - 1.5, egui::Stroke::new(1.2, color));
        }
    }
}

/// Paint the first `kept` badge items left to right from `x`, each a state
/// icon followed by its count, vertically centred on `y`.
#[allow(clippy::too_many_arguments)]
fn paint_badges(
    painter: &egui::Painter,
    items: &[(BadgeKind, String, f32)],
    kept: usize,
    mut x: f32,
    y: f32,
    font: &egui::FontId,
    theme: Theme,
    text: egui::Color32,
) {
    for (kind, count, width) in items.iter().take(kept) {
        paint_badge_icon(
            painter,
            *kind,
            egui::pos2(x + tabbar::BADGE_ICON * 0.5, y),
            theme,
        );
        x += tabbar::BADGE_ICON + tabbar::BADGE_ICON_GAP;
        painter.text(
            egui::pos2(x, y),
            egui::Align2::LEFT_CENTER,
            count,
            font.clone(),
            text,
        );
        x += width + tabbar::BADGE_ITEM_GAP;
    }
}

/// Bundled egui fonts do not reliably supply the up/down-arrow glyphs.
fn paint_arrow(painter: &egui::Painter, center: egui::Pos2, up: bool, color: egui::Color32) {
    let direction = if up { -1.0 } else { 1.0 };
    let tip = center + egui::vec2(0.0, 4.0 * direction);
    let stroke = egui::Stroke::new(1.5, color);
    painter.line_segment([center - egui::vec2(0.0, 4.0 * direction), tip], stroke);
    painter.line_segment([center + egui::vec2(-3.5, 0.5 * direction), tip], stroke);
    painter.line_segment([tip, center + egui::vec2(3.5, 0.5 * direction)], stroke);
}

impl TabbarUi {
    pub(crate) fn clear(&mut self) {
        self.targets.clear();
        self.rects.clear();
        self.popover_rect = None;
        self.popover_rows.clear();
        self.menu_rect = None;
        self.hover_card_rect = None;
    }

    pub(crate) fn target_at(&self, x: f32, y: f32) -> StripTarget {
        tabbar::strip_target_at(&self.targets, x, y)
    }

    pub(crate) fn source_at(&self, x: f32, y: f32) -> Option<(u64, [f32; 4])> {
        let StripTarget::Tab(id) = self.target_at(x, y) else {
            return None;
        };
        self.rects.iter().find(|(tab, _)| *tab == id).copied()
    }

    /// True when logical `(x, y)` falls on the painted tray popover.
    pub(crate) fn popover_contains(&self, x: f32, y: f32) -> bool {
        self.popover_rect
            .is_some_and(|r| x >= r[0] && x < r[2] && y >= r[1] && y < r[3])
    }

    /// Parked tab ID whose clipped body rect in the background-tab popover
    /// contains logical `(x, y)` (excluding its `↑` and `×` buttons).
    pub(crate) fn popover_row_at(&self, x: f32, y: f32) -> Option<u64> {
        self.popover_rows
            .iter()
            .rev()
            .find(|(_, r)| x >= r[0] && x < r[2] && y >= r[1] && y < r[3])
            .map(|(id, _)| *id)
    }

    /// True when logical `(x, y)` falls on the painted tab context menu.
    pub(crate) fn menu_contains(&self, x: f32, y: f32) -> bool {
        self.menu_rect
            .is_some_and(|r| x >= r[0] && x < r[2] && y >= r[1] && y < r[3])
    }

    fn record(&mut self, target: StripTarget, rect: egui::Rect, clip: egui::Rect) {
        let rect = rect.intersect(clip);
        if rect.is_positive() {
            self.targets.push((target, coords(rect)));
        }
    }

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
        egui::Area::new(egui::Id::new("tabbar"))
            .fixed_pos(egui::Pos2::ZERO)
            .movable(false)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_width(view.width);
                ui.set_height(view.height);
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(view.width, view.height),
                    ),
                    0.0,
                    theme.background.as_egui_color(),
                );
                let container_w =
                    tabbar::container_width_points(view.width, view.background.len(), config);
                let container_h = (view.height - config.inset_y * 2.0).max(1.0);
                let container = egui::Rect::from_min_size(
                    egui::pos2(tabbar::leading_inset_points(config), config.inset_y),
                    egui::vec2(container_w, container_h),
                );
                let tab_w = tabbar::tab_width(container_w, view.tabs.len(), config);
                let font = egui::TextStyle::Body.resolve(ui.style());
                if self.title_font.as_ref() != Some(&font) || self.title_widths.len() > 512 {
                    self.title_widths.clear();
                    self.title_font = Some(font.clone());
                }
                let layout = DragLayout {
                    viewport: coords(container),
                    left: container.left() - self.scroll_offset,
                    width: tab_w,
                    count: view.tabs.len(),
                };
                let next_offset = drag.scroll_offset(
                    layout,
                    self.scroll_offset,
                    ctx.input(|input| input.stable_dt),
                );
                if next_offset != self.scroll_offset {
                    self.scroll_offset = next_offset;
                    // Only a live edge drag with scroll room schedules frames.
                    // No permanent polling or animation remains after release.
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
                if container_w > 0.0 {
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(container)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                        |ui| {
                            let scroll = egui::ScrollArea::horizontal()
                                .id_salt("tabs")
                                .max_width(container_w)
                                .max_height(container_h)
                                .auto_shrink([false, false])
                                // The pointer reorders tabs, never drags the
                                // scroll area. Wheel/trackpad scrolling remains.
                                .scroll_source(egui::scroll_area::ScrollSource::MOUSE_WHEEL)
                                .scroll_bar_visibility(
                                    egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                                )
                                .horizontal_scroll_offset(self.scroll_offset)
                                .show(ui, |ui| {
                                    let (_, content) = ui.allocate_space(egui::vec2(
                                        tab_w * view.tabs.len() as f32,
                                        container_h,
                                    ));
                                    let clip = container.intersect(ui.clip_rect());
                                    ui.set_clip_rect(clip);
                                    let layout = DragLayout {
                                        viewport: coords(clip),
                                        left: content.left(),
                                        ..layout
                                    };
                                    let source = view
                                        .tabs
                                        .iter()
                                        .position(|tab| Some(tab.id) == drag.source());
                                    let preview = source.and_then(|_| drag.preview(layout));
                                    let style = TabStyle {
                                        config,
                                        theme,
                                        font: font.clone(),
                                        clip,
                                        suppress_clicks,
                                        menu_open: view.context_menu.is_some(),
                                        count: view.tabs.len(),
                                        active: view.active,
                                        now: view.now,
                                        attention,
                                    };
                                    let menu_tab_id =
                                        view.context_menu.as_ref().map(|menu| menu.tab_id);
                                    for (i, tab) in view.tabs.iter().enumerate() {
                                        if preview.is_some() && source == Some(i) {
                                            continue;
                                        }
                                        let slot = match (source, preview) {
                                            (Some(from), Some(preview)) => {
                                                tabbar::index_after_move(i, from, preview.to)
                                            }
                                            _ => i,
                                        };
                                        self.paint_tab(
                                            ui,
                                            TabCell {
                                                tab,
                                                rect: egui::Rect::from_min_size(
                                                    egui::pos2(
                                                        content.left() + slot as f32 * tab_w,
                                                        content.top(),
                                                    ),
                                                    egui::vec2(tab_w, container_h),
                                                ),
                                                index: i,
                                                active: view.active == Some(i),
                                                single: view.tabs.len() == 1,
                                                dragging: false,
                                                menu_target: menu_tab_id == Some(tab.id),
                                            },
                                            &style,
                                            &mut out,
                                        );
                                    }
                                    // Paint the grabbed tab last, above its
                                    // neighbours, but still clipped to the strip.
                                    if let (Some(from), Some(preview)) = (source, preview) {
                                        self.paint_tab(
                                            ui,
                                            TabCell {
                                                tab: &view.tabs[from],
                                                rect: egui::Rect::from_min_size(
                                                    egui::pos2(preview.left, content.top()),
                                                    egui::vec2(tab_w, container_h),
                                                ),
                                                index: from,
                                                active: true,
                                                single: false,
                                                dragging: true,
                                                menu_target: false,
                                            },
                                            &style,
                                            &mut out,
                                        );
                                        out.reordered_tab = drag.drop_action(layout, from);
                                    }
                                });
                            self.scroll_offset = scroll.state.offset.x;
                        },
                    );
                    let painter = ui.painter();
                    painter.rect_stroke(
                        container,
                        egui::CornerRadius::same(config.corner_radius_bar),
                        egui::Stroke::new(
                            2.0 / painter.pixels_per_point(),
                            theme.tab_border.as_egui_color().gamma_multiply(0.5),
                        ),
                        egui::StrokeKind::Inside,
                    );
                }
                let p = tabbar::plus_rect(view.width, view.background.len(), config);
                let rect =
                    egui::Rect::from_min_size(egui::pos2(p[0], p[1]), egui::vec2(p[2], p[3]));
                let response = ui.interact(rect, egui::Id::new("new_tab"), egui::Sense::CLICK);
                self.record(StripTarget::NewTab, rect, ui.clip_rect());
                let fg = theme.foreground.as_egui_color();
                let painter = ui.painter();
                painter.circle_filled(
                    rect.center(),
                    config.plus_diameter * 0.5 - 1.0,
                    if response.hovered() {
                        theme.tab_active_bg.as_egui_color()
                    } else {
                        theme.background.as_egui_color()
                    },
                );
                painter.circle_stroke(
                    rect.center(),
                    config.plus_diameter * 0.5 - 1.0,
                    egui::Stroke::new(1.0, theme.tab_border.as_egui_color()),
                );
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "+",
                    font.clone(),
                    if response.hovered() {
                        fg
                    } else {
                        fg.gamma_multiply(0.55)
                    },
                );
                out.new_tab = response.clicked() && !suppress_clicks;
                if let Some(tray) = tray {
                    self.paint_tray(
                        ui,
                        tray,
                        &view,
                        config,
                        theme,
                        &font,
                        suppress_clicks,
                        &mut out,
                    );
                }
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

    /// Tray badge: count + running/finished state dot. Non-focusable, so it
    /// never takes keyboard ownership from the terminal.
    #[allow(clippy::too_many_arguments)]
    fn paint_tray(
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
            let accent = glow_color(status, theme);
            painter.rect_stroke(
                rect,
                radius,
                egui::Stroke::new(1.5, accent.gamma_multiply(intensity)),
                egui::StrokeKind::Inside,
            );
            painter.rect_stroke(
                rect,
                radius,
                egui::Stroke::new(3.0, accent.gamma_multiply(intensity * 0.3)),
                egui::StrokeKind::Outside,
            );
        }
        let attention = view
            .background
            .iter()
            .any(|tab| tab.attention || tab.status.blocked > 0);
        let running = view
            .background
            .iter()
            .any(|tab| tab.running || tab.status.working > 0);
        let dot = if attention {
            theme.palette[3]
        } else if running {
            theme.palette[2]
        } else {
            theme.tab_border
        };
        painter.circle_filled(
            egui::pos2(rect.left() + 8.0, rect.center().y),
            3.0,
            dot.as_egui_color(),
        );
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
    fn show_popover(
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
                            let font = egui::TextStyle::Body.resolve(ui.style());
                            if self.title_font.as_ref() != Some(&font)
                                || self.title_widths.len() > 512
                            {
                                self.title_widths.clear();
                                self.title_font = Some(font.clone());
                            }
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
                        });
                });
            });
        self.popover_rect = Some(coords(area.response.rect));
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
        let dot = if tab.attention || tab.status.blocked > 0 {
            theme.palette[3]
        } else if tab.running || tab.status.working > 0 {
            theme.palette[2]
        } else {
            theme.tab_border
        };
        painter.circle_filled(
            egui::pos2(rect.left() + 10.0, rect.center().y),
            3.0,
            dot.as_egui_color(),
        );
        let mut max_title = (rect.width() - 58.0).max(0.0);
        let mut measure = |text: &str| {
            if let Some(width) = self.title_widths.get(text) {
                return *width;
            }
            let width = painter
                .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE)
                .size()
                .x;
            self.title_widths.insert(text.to_owned(), width);
            width
        };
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

    /// Right-click context menu for one foreground tab. Every control uses
    /// non-focusable `Sense::CLICK` so the terminal keeps keyboard/IME
    /// ownership and clicks on disabled rows or separators never leak to the
    /// strip underneath.
    fn show_context_menu(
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
        let id = menu.tab_id;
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
                    });
            });
        self.menu_rect = Some(coords(area.response.rect));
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

    /// Chrome-style hover card anchored below a foreground tab or beside a
    /// parked row in the background-tab popover. Non-interactable and
    /// non-focusable so pointer input and keyboard/IME ownership never change.
    fn show_hover_card(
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
        let anchor = match card.anchor {
            HoverAnchor::Strip(id) => {
                if view.popover_open {
                    return;
                }
                let Some((_, tab_rect)) = self
                    .targets
                    .iter()
                    .find(|(target, _)| *target == StripTarget::Tab(id))
                else {
                    return;
                };
                tabbar::hover_card_pos(
                    *tab_rect,
                    view.height,
                    [view.width, view.screen_height],
                    [outer_w, est_h],
                )
            }
            HoverAnchor::Popover(id) => {
                if !view.popover_open {
                    return;
                }
                let Some(popover_rect) = self.popover_rect else {
                    return;
                };
                let Some((_, row_rect)) =
                    self.popover_rows.iter().find(|(row_id, _)| *row_id == id)
                else {
                    return;
                };
                tabbar::popover_hover_card_pos(
                    popover_rect,
                    *row_rect,
                    view.height,
                    [view.width, view.screen_height],
                    [outer_w, est_h],
                )
            }
        };
        let bounds = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(view.width.max(1.0), view.screen_height.max(1.0)),
        );
        let fg = theme.foreground.as_egui_color();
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
                        ui.set_width(inner_w);
                        ui.set_max_width(inner_w);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let mut detail_font = egui::TextStyle::Small.resolve(ui.style());
                        detail_font.size = HOVER_CARD_DETAIL_FONT_SIZE;
                        ui.add(
                            egui::Label::new(egui::RichText::new(&card.title).strong().color(fg))
                                .selectable(false)
                                .wrap(),
                        );
                        if let Some(command) = card.command.as_deref() {
                            ui.add_space(4.0);
                            let line_h = ui.fonts_mut(|f| f.row_height(&detail_font));
                            let dot_color = if card.attention {
                                theme.palette[3]
                            } else if card.running {
                                theme.palette[2]
                            } else {
                                theme.tab_border
                            }
                            .as_egui_color();
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let (dot_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(6.0, line_h),
                                    egui::Sense::hover(),
                                );
                                ui.painter().circle_filled(
                                    egui::pos2(dot_rect.center().x, dot_rect.center().y),
                                    3.0,
                                    dot_color,
                                );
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
                        if card.cpu_text.is_some()
                            || card.ram_text.is_some()
                            || card.process_count > 0
                        {
                            ui.add_space(7.0);
                            let (sep_rect, _) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 1.0),
                                egui::Sense::hover(),
                            );
                            ui.painter().line_segment(
                                [
                                    egui::pos2(sep_rect.left(), sep_rect.center().y),
                                    egui::pos2(sep_rect.right(), sep_rect.center().y),
                                ],
                                egui::Stroke::new(
                                    1.0,
                                    theme.tab_border.as_egui_color().gamma_multiply(0.45),
                                ),
                            );
                            ui.add_space(6.0);
                            let label_color = fg.gamma_multiply(0.55);
                            let cpu = card.cpu_text.as_deref().unwrap_or("—");
                            let ram = card.ram_text.as_deref().unwrap_or("—");
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new("CPU")
                                            .font(detail_font.clone())
                                            .color(label_color),
                                    )
                                    .selectable(false),
                                );
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(cpu)
                                            .font(detail_font.clone())
                                            .strong()
                                            .color(fg),
                                    )
                                    .selectable(false),
                                );
                                ui.add_space(10.0);
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new("RAM")
                                            .font(detail_font.clone())
                                            .color(label_color),
                                    )
                                    .selectable(false),
                                );
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(ram)
                                            .font(detail_font.clone())
                                            .strong()
                                            .color(fg),
                                    )
                                    .selectable(false),
                                );
                                if card.process_count > 1 {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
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
                                        },
                                    );
                                }
                            });
                        }
                    });
            });
        self.hover_card_rect = Some(coords(area.response.rect));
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
            index,
            active,
            single,
            dragging,
            menu_target,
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
        let fg = style.theme.foreground.as_egui_color();
        let dim = fg.gamma_multiply(0.55);
        let bg = style.theme.tab_active_bg.as_egui_color();
        let border = style.theme.tab_border.as_egui_color();
        let pill = rect.shrink2(egui::vec2(
            tabbar::TAB_PILL_INSET_X,
            tabbar::TAB_PILL_INSET_Y,
        ));
        let radius = egui::CornerRadius::same(config.corner_radius_tab);
        if active {
            painter.rect_filled(pill, radius, bg);
            painter.rect_stroke(
                pill,
                radius,
                egui::Stroke::new(1.0, border),
                egui::StrokeKind::Inside,
            );
        } else if !single && (hovered || menu_target) {
            painter.rect_filled(pill, radius, bg.gamma_multiply(0.45));
        } else if !single
            && !style.suppress_clicks
            && index + 1 < style.count
            && style.active != Some(index + 1)
        {
            painter.line_segment(
                [
                    egui::pos2(rect.right(), pill.top() + 4.0),
                    egui::pos2(rect.right(), pill.bottom() - 4.0),
                ],
                egui::Stroke::new(1.0, border.gamma_multiply(0.5)),
            );
        }
        // Attention glow: an accent outline with a soft halo, breathing
        // during the pulse and steady afterwards (no frames once settled).
        if let Some(started) = tab.glow {
            let (intensity, _) = tabbar::glow(started, style.now, style.attention);
            if intensity > 0.0 {
                let accent = glow_color(&tab.status, style.theme);
                painter.rect_stroke(
                    pill,
                    radius,
                    egui::Stroke::new(1.5, accent.gamma_multiply(intensity)),
                    egui::StrokeKind::Inside,
                );
                painter.rect_stroke(
                    pill,
                    radius,
                    egui::Stroke::new(3.0, accent.gamma_multiply(intensity * 0.3)),
                    egui::StrokeKind::Outside,
                );
            }
        }
        let mut shortcut = (!single).then(|| tabbar::shortcut_label(index)).flatten();
        let mut max_title = if single {
            tabbar::single_tab_title_max_width(rect.width(), config)
        } else {
            tabbar::title_max_width(rect.width(), shortcut.is_some(), config)
        };
        let mut measure = |text: &str| {
            if let Some(width) = self.title_widths.get(text) {
                return *width;
            }
            let width = painter
                .layout_no_wrap(text.to_owned(), style.font.clone(), egui::Color32::WHITE)
                .size()
                .x;
            self.title_widths.insert(text.to_owned(), width);
            width
        };
        // Both left controls need their own space. On narrow tabs omit the
        // shortcut hint rather than losing even the title's ellipsis.
        if shortcut.is_some() && max_title < measure("…") {
            shortcut = None;
            max_title = tabbar::title_max_width(rect.width(), false, config);
        }
        // Status badge right of the title; items drop on narrow tabs before
        // the title would lose its ellipsis.
        let badges = badge_items(&tab.status, &mut measure);
        let widths: Vec<f32> = badges.iter().map(|(_, _, w)| *w).collect();
        let (kept, badge_w) = tabbar::fit_badges(&widths, max_title);
        let title = tabbar::fit_title(&tab.title, max_title - badge_w, &mut measure);
        // Title and badge are centred together, the badge right after the
        // text; without a badge this is the usual centred title.
        let (title_x, badge_x) = tabbar::title_badge_layout(
            body.left() + config.gap,
            max_title,
            measure(&title),
            badge_w,
        );
        let text_color = if active || hovered || menu_target {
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
            &painter,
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
        if !single && !style.suppress_clicks && hovered {
            // The hit box starts with a leading margin; centre in the rest.
            let glyph = close.center() + egui::vec2(tabbar::TAB_CLOSE_LEAD / 2.0, 0.0);
            if close_hovered {
                painter.circle_filled(glyph, 8.0, border.gamma_multiply(0.6));
            }
            painter.text(
                glyph,
                egui::Align2::CENTER_CENTER,
                "×",
                style.font.clone(),
                if close_hovered { fg } else { dim },
            );
        }
        if !style.suppress_clicks && hovered {
            if park_hovered {
                painter.circle_filled(park.center(), 8.0, border.gamma_multiply(0.6));
            }
            paint_arrow(
                &painter,
                park.center(),
                false,
                if park_hovered { fg } else { dim },
            );
        }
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, Pos2, pos2};

    /// Replay the same native gesture updates as App before running the real
    /// egui widget. No Window, surface, GPU or mock tab-strip painter is used.
    struct Harness {
        ctx: egui::Context,
        strip: TabbarUi,
        drag: TabDrag,
        config: TabbarConfig,
        tabs: Vec<TabLabel>,
        background: Vec<BackgroundTabLabel>,
        active: Option<usize>,
        peeking: Option<u64>,
        popover_open: bool,
        context_menu: Option<TabContextMenuView>,
        hover_card: Option<TabHoverCardView>,
        width: f32,
        height: f32,
        time: f64,
        now: Instant,
        delay: Duration,
        shapes: Vec<egui::epaint::ClippedShape>,
    }

    impl Harness {
        fn new(count: usize, width: f32) -> Self {
            let mut harness = Self {
                ctx: egui::Context::default(),
                strip: TabbarUi::default(),
                drag: TabDrag::default(),
                config: TabbarConfig::default(),
                tabs: (0..count)
                    .map(|i| TabLabel {
                        id: 100 + i as u64 * 10,
                        title: "same label".into(),
                        ..Default::default()
                    })
                    .collect(),
                background: Vec::new(),
                active: Some(0),
                peeking: None,
                popover_open: false,
                context_menu: None,
                hover_card: None,
                width,
                height: 600.0,
                time: 0.0,
                now: Instant::now(),
                delay: Duration::MAX,
                shapes: Vec::new(),
            };
            // egui Areas need an initial layout pass before interaction.
            for _ in 0..3 {
                harness.frame(Vec::new());
            }
            harness
        }

        fn frame(&mut self, events: Vec<Event>) -> TabbarOutput {
            for event in &events {
                match *event {
                    Event::PointerMoved(pos) => {
                        if self.drag.captures_pointer()
                            && let Some(id) = self.drag.moved([pos.x, pos.y])
                        {
                            self.active = self.tabs.iter().position(|tab| tab.id == id);
                        }
                    }
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        ..
                    } => {
                        if pressed {
                            if !self.strip.menu_contains(pos.x, pos.y) {
                                let source = self
                                    .strip
                                    .source_at(pos.x, pos.y)
                                    .filter(|_| self.tabs.len() > 1);
                                self.drag.begin(source, [pos.x, pos.y]);
                            }
                        } else {
                            self.drag.release();
                        }
                    }
                    Event::PointerGone => self.drag.pointer_gone(),
                    _ => {}
                }
            }
            self.time += 1.0 / 60.0;
            self.ctx.begin_pass(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(self.width, self.height),
                )),
                events,
                time: Some(self.time),
                ..Default::default()
            });
            let out = self.strip.show(
                &self.ctx,
                TabbarView {
                    width: self.width,
                    height: self.config.height,
                    screen_height: self.height,
                    tabs: &self.tabs,
                    active: self.active,
                    background: &self.background,
                    peeking: self.peeking,
                    popover_open: self.popover_open,
                    context_menu: self.context_menu.clone(),
                    hover_card: self.hover_card.clone(),
                    now: self.now,
                },
                &mut self.drag,
                &self.config,
                Theme::default(),
            );
            let mut full = self.ctx.end_pass();
            self.delay = full
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .map_or(Duration::MAX, |out| out.repaint_delay);
            self.shapes = std::mem::take(&mut full.shapes);
            full.drop_without_applying_deltas();
            out
        }

        fn rect(&self, id: u64) -> [f32; 4] {
            self.strip
                .rects
                .iter()
                .find(|(tab, _)| *tab == id)
                .unwrap()
                .1
        }

        fn park_rect(&self, id: u64) -> egui::Rect {
            let r = self.rect(id);
            let close = if self.tabs.len() > 1 {
                (tabbar::TAB_CLOSE_LEAD + self.config.close_reserve).clamp(0.0, r[2] - r[0])
            } else {
                tabbar::SINGLE_TAB_PARK_LEAD
            };
            let park = tabbar::park_hit(r[0] + close, r[2] - r[0] - close, r[3] - r[1]);
            // Painting uses the full cell; the recorded hit rect may have
            // a subpixel edge clipped by egui's scroll viewport at this DPI.
            egui::Rect::from_min_size(pos2(park[0], r[1]), egui::vec2(park[2], park[3]))
        }

        fn body(&self, id: u64) -> Pos2 {
            let r = self.rect(id);
            let park = self.park_rect(id);
            pos2((park.right() + r[2]) * 0.5, park.center().y)
        }

        fn park(&self, id: u64) -> Pos2 {
            self.park_rect(id).center()
        }

        fn button(pos: Pos2, pressed: bool) -> Vec<Event> {
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        }

        fn idle(&mut self) {
            for _ in 0..10 {
                self.frame(Vec::new());
            }
            assert_eq!(
                self.delay,
                Duration::MAX,
                "no perpetual drag/edge-scroll repaint"
            );
            assert_eq!(
                self.ctx.memory(|m| m.focused()),
                None,
                "chrome never takes keyboard focus"
            );
        }
    }

    #[test]
    fn border_outlines_only_the_tab_group_including_a_single_tab() {
        for count in [1, 3, 8] {
            for scale in [1.0, 1.25, 2.0] {
                let mut h = Harness::new(count, 380.0);
                h.config.corner_radius_bar = 9;
                h.ctx.set_pixels_per_point(scale);
                // Inspect the final color, after the Area's initial fade-in.
                h.time += 1.0;
                h.idle();
                let container = egui::Rect::from_min_size(
                    pos2(tabbar::leading_inset_points(&h.config), h.config.inset_y),
                    egui::vec2(
                        tabbar::container_width_points(h.width, h.background.len(), &h.config),
                        h.config.height - h.config.inset_y * 2.0,
                    ),
                );
                let border = h.shapes.iter().find_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect)
                        if rect.rect == container && rect.stroke.width > 0.0 =>
                    {
                        Some(rect)
                    }
                    _ => None,
                });
                let border = border.expect("visible group paints a border even for one tab");
                assert_eq!(border.stroke.width, 2.0 / scale);
                assert_eq!(
                    border.stroke.color,
                    Theme::default()
                        .tab_border
                        .as_egui_color()
                        .gamma_multiply(0.5)
                );
                assert_eq!(
                    border.corner_radius,
                    egui::CornerRadius::same(h.config.corner_radius_bar)
                );
                assert_eq!(border.stroke_kind, egui::StrokeKind::Inside);
                assert_eq!(border.fill, egui::Color32::TRANSPARENT);
                assert!(
                    container.right()
                        < tabbar::plus_rect(h.width, h.background.len(), &h.config)[0]
                );
                assert!(
                    h.shapes.iter().all(|clipped| !matches!(
                        &clipped.shape,
                        egui::Shape::LineSegment { points, .. }
                            if points[0].x == 0.0 && points[1].x == h.width
                    )),
                    "no border spans the whole bar"
                );

                h.config.height = 0.0;
                h.frame(Vec::new());
                assert!(h.shapes.is_empty(), "hidden bar paints no border");
            }
        }
    }

    #[test]
    fn body_click_close_and_plus_keep_their_actions_without_keyboard_focus() {
        let mut h = Harness::new(3, 800.0);
        let pos = h.body(110);
        h.frame(Harness::button(pos, true));
        let out = h.frame(Harness::button(pos + egui::vec2(2.0, 0.0), false));
        assert_eq!(out.selected_tab, Some(110));
        assert_eq!(out.reordered_tab, None);

        let rect = h.rect(110);
        let close = pos2(rect[0] + 8.0, pos.y);
        assert!(h.strip.source_at(close.x, close.y).is_none());
        h.frame(Harness::button(close, true));
        let out = h.frame(Harness::button(close, false));
        assert_eq!(out.close_tab, Some(110));
        assert_eq!(out.selected_tab, None);
        assert_eq!(out.reordered_tab, None);

        let p = tabbar::plus_rect(h.width, h.background.len(), &h.config);
        let plus = pos2(p[0] + p[2] * 0.5, p[1] + p[3] * 0.5);
        assert!(h.strip.source_at(plus.x, plus.y).is_none());
        h.frame(Harness::button(plus, true));
        assert!(h.frame(Harness::button(plus, false)).new_tab);
        h.idle();
    }

    #[test]
    fn park_buttons_target_stable_ids_including_lone_tabs_and_during_peeks() {
        for (count, index) in [(1, 0), (3, 0), (3, 1), (12, 9)] {
            for peeking in [false, true] {
                let mut h = Harness::new(count, count as f32 * 100.0 + 200.0);
                let id = h.tabs[index].id;
                if peeking {
                    h.background.push(BackgroundTabLabel {
                        id: 900,
                        title: "background task".into(),
                        running: true,
                        attention: false,
                        ..Default::default()
                    });
                    h.active = None;
                    h.peeking = Some(900);
                    h.frame(Vec::new());
                }
                let park = h.park(id);
                assert_eq!(h.strip.target_at(park.x, park.y), StripTarget::Park(id));
                assert!(h.strip.source_at(park.x, park.y).is_none());
                h.frame(Harness::button(park, true));
                assert_eq!(h.drag.source(), None);
                h.tabs[index].title = "renamed while pressed".into();
                let out = h.frame(Harness::button(park, false));
                assert_eq!(out.park_tab, Some(id));
                assert_eq!(out.selected_tab, None);
                assert_eq!(out.close_tab, None);
                assert_eq!(out.reordered_tab, None);
                assert_eq!(out.unpark_tab, None);
                assert!(!out.new_tab);
                assert!(!h.drag.suppress_clicks());
                h.frame(vec![Event::PointerGone]);
                h.idle();
            }
        }
    }

    #[test]
    fn park_arrow_sits_left_beside_close_without_moving_the_title_or_hiding_a_fitting_hint() {
        for (count, index, width, show_hint) in [
            (1, 0, 300.0, false),
            (3, 1, 550.0, true),
            (8, 0, 380.0, false),
            (12, 9, 1400.0, false),
        ] {
            for scale in [1.0, 1.25, 2.0] {
                let mut h = Harness::new(count, width);
                // Narrow tabs: too small for the ellipsis beside the shortcut.
                if count == 8 {
                    h.config.min_tab_width = 90.0;
                }
                h.ctx.set_pixels_per_point(scale);
                h.tabs[index].title = "A".repeat(80);
                h.time += 1.0;
                h.idle();
                let title = |h: &Harness| {
                    h.shapes
                        .iter()
                        .find_map(|clipped| match &clipped.shape {
                            egui::Shape::Text(text) if text.galley.job.text.starts_with('A') => {
                                Some((
                                    text.galley.job.text.clone(),
                                    egui::Rect::from_min_size(text.pos, text.galley.size()),
                                ))
                            }
                            _ => None,
                        })
                        .expect("tab title painted")
                };
                let before = title(&h);
                let id = h.tabs[index].id;
                let r = h.rect(id);
                let park = h.park(id);
                let stem = [park - egui::vec2(0.0, 4.0), park + egui::vec2(0.0, 4.0)];
                let arrow_painted = |h: &Harness| {
                    h.shapes.iter().any(|clipped| {
                        matches!(
                            clipped.shape,
                            egui::Shape::LineSegment { points, .. } if points == stem
                        )
                    })
                };
                assert!(!arrow_painted(&h), "park arrow hidden without hover");
                let hint = tabbar::shortcut_label(index);
                let hint_painted = |h: &Harness| {
                    h.shapes.iter().any(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) => Some(&text.galley.job.text) == hint.as_ref(),
                        _ => false,
                    })
                };
                assert_eq!(hint_painted(&h), show_hint);

                let park_rect = h
                    .strip
                    .targets
                    .iter()
                    .find(|(target, _)| *target == StripTarget::Park(id))
                    .unwrap()
                    .1;
                let close_rect = h
                    .strip
                    .targets
                    .iter()
                    .find(|(target, _)| *target == StripTarget::Close(id));
                if count > 1 {
                    let close_rect = close_rect.expect("multi-tab close hit box").1;
                    assert_eq!(park_rect[0], close_rect[2], "↓ immediately follows ×");
                    assert_eq!(park_rect[1], close_rect[1]);
                    assert_eq!(park_rect[3], close_rect[3]);
                } else {
                    assert!(close_rect.is_none());
                    assert_eq!(
                        park_rect[0],
                        r[0] + tabbar::SINGLE_TAB_PARK_LEAD,
                        "lone tab insets ↓ from the container edge"
                    );
                }

                h.frame(vec![Event::PointerMoved(h.body(id))]);
                assert!(
                    arrow_painted(&h),
                    "down arrow is painted geometry, not a font glyph: count={count}, scale={scale}, stem={stem:?}"
                );
                assert_eq!(
                    hint_painted(&h),
                    show_hint,
                    "hover leaves the right hint unchanged"
                );
                assert_eq!(title(&h), before, "hover does not move or re-fit the title");
                assert!(before.1.left() >= park_rect[2]);
                let right_reserve = if show_hint {
                    h.config.shortcut_reserve
                } else {
                    0.0
                };
                assert!(before.1.right() <= r[2] - right_reserve);

                h.frame(vec![Event::PointerGone]);
                // egui retains PointerGone's interact_pos through this pass
                // so a same-pass release can still target its widget.
                h.frame(Vec::new());
                assert!(!arrow_painted(&h));
                assert_eq!(title(&h), before);
                h.idle();
            }
        }
    }

    fn painted_texts(h: &Harness) -> Vec<String> {
        h.shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn attention_pulse_repaints_until_settled_then_stops() {
        let mut h = Harness::new(2, 800.0);
        let start = h.now;
        h.tabs[1].glow = Some(start);
        h.frame(Vec::new());
        assert!(h.delay <= Duration::from_millis(16), "pulsing");
        h.now = start + tabbar::GLOW_PULSE;
        h.idle();
        // Parked tabs pulse through the tray, then settle the same way.
        h.background = vec![BackgroundTabLabel {
            id: 900,
            title: "agent".into(),
            glow: Some(h.now),
            ..Default::default()
        }];
        h.frame(Vec::new());
        assert!(h.delay <= Duration::from_millis(16));
        h.now += tabbar::GLOW_PULSE;
        h.idle();
        // Settled popover rows paint their glow bar without frames, once
        // the popover's own opening settles.
        h.popover_open = true;
        h.frame(Vec::new());
        h.time += 1.0;
        h.frame(Vec::new());
        h.time += 1.0;
        h.idle();
        h.popover_open = false;
        // A static glow never schedules frames.
        h.config.attention = "static".into();
        h.tabs[0].glow = Some(h.now);
        h.idle();
    }

    /// Painted rect of the first text shape equal to `wanted`.
    fn text_rect(h: &Harness, wanted: &str) -> egui::Rect {
        h.shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.job.text == wanted => {
                    Some(text.galley.rect.translate(text.pos.to_vec2()))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{wanted:?} not painted: {:?}", painted_texts(h)))
    }

    #[test]
    fn status_badge_follows_the_title_text_in_strip_and_popover() {
        let status = StatusSummary {
            working: 2,
            ..Default::default()
        };
        let mut h = Harness::new(2, 800.0);
        h.tabs[0].title = "opencode".into();
        h.tabs[0].status = status;
        h.background = vec![BackgroundTabLabel {
            id: 900,
            title: "agent".into(),
            status: StatusSummary {
                blocked: 3,
                ..Default::default()
            },
            ..Default::default()
        }];
        h.popover_open = true;
        h.frame(Vec::new());
        h.frame(Vec::new());
        let expected = tabbar::BADGE_ITEM_GAP + tabbar::BADGE_ICON + tabbar::BADGE_ICON_GAP;
        for (title, count) in [("opencode", "2"), ("agent", "3")] {
            let gap = text_rect(&h, count).left() - text_rect(&h, title).right();
            assert!((gap - expected).abs() < 1.0, "{title}: gap {gap}");
        }
        // The strip group stays centred in the tab: equal slack both sides.
        let tab = h.rect(100);
        let left = text_rect(&h, "opencode").left() - tab[0];
        let right = tab[2] - text_rect(&h, "2").right();
        assert!(left > 30.0 && right > 30.0, "{left} / {right}");
    }

    #[test]
    fn every_badge_kind_paints_an_icon_without_glyph_text() {
        let mut h = Harness::new(2, 1200.0);
        h.tabs[0].title = "t".into();
        h.tabs[0].status = StatusSummary {
            blocked: 1,
            working: 2,
            idle: 3,
            done: 4,
            error: 5,
        };
        h.frame(Vec::new());
        let texts = painted_texts(&h);
        for count in ["1", "2", "3", "4", "5"] {
            assert!(texts.iter().any(|t| t == count), "{texts:?}");
        }
        assert!(
            !texts
                .iter()
                .any(|t| ["↻", "✓", "✕", "!"].contains(&t.as_str())),
            "icons are vector shapes: {texts:?}"
        );
        // Each icon adds non-text shapes between its predecessor's count
        // and its own count.
        let non_text = |from: f32, to: f32| {
            h.shapes
                .iter()
                .filter(|c| {
                    !matches!(c.shape, egui::Shape::Text(_))
                        && c.shape.visual_bounding_rect().center().x > from
                        && c.shape.visual_bounding_rect().center().x < to
                })
                .count()
        };
        let mut previous = text_rect(&h, "t").right();
        // Display order: blocked, working, error, done, idle.
        for count in ["1", "2", "5", "4", "3"] {
            let rect = text_rect(&h, count);
            assert!(non_text(previous, rect.left()) > 0, "icon before {count}");
            previous = rect.right();
        }
    }

    #[test]
    fn status_badges_paint_counts_and_yield_to_the_title_on_narrow_tabs() {
        let status = StatusSummary {
            blocked: 1,
            working: 23,
            ..Default::default()
        };
        let mut h = Harness::new(2, 800.0);
        h.tabs[0].title = "opencode".into();
        h.tabs[0].status = status;
        h.frame(Vec::new());
        let texts = painted_texts(&h);
        assert!(texts.iter().any(|t| t == "23"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "opencode"), "{texts:?}");
        // Narrowing the strip drops badge items before the title loses
        // its space: whenever a count is painted, so is a title.
        let mut dropped_badge_kept_title = false;
        for width in (200..=800).step_by(10) {
            let mut h = Harness::new(2, width as f32);
            h.config.min_tab_width = 1.0;
            h.tabs[0].title = "opencode".into();
            h.tabs[0].status = status;
            h.frame(Vec::new());
            let texts = painted_texts(&h);
            let badge = texts.iter().any(|t| t == "1" || t == "23");
            let title = texts.iter().any(|t| t.starts_with("op"));
            assert!(!badge || title, "width {width}: {texts:?}");
            dropped_badge_kept_title |= title && !texts.iter().any(|t| t == "23");
        }
        assert!(dropped_badge_kept_title);
    }

    #[test]
    fn park_tooltip_settles_without_keyboard_focus_or_permanent_repaints() {
        let mut h = Harness::new(2, 800.0);
        h.frame(vec![Event::PointerMoved(h.park(100))]);
        assert_ne!(h.delay, Duration::MAX, "hover schedules the tooltip delay");
        h.time += 1.0;
        h.frame(Vec::new());
        // Let the tooltip's initial sizing/fade pass settle too.
        h.time += 1.0;
        h.idle();
        assert!(h.shapes.iter().any(|clipped| matches!(
            &clipped.shape,
            egui::Shape::Text(text) if text.galley.job.text == "Send to background"
        )));
        h.frame(vec![Event::PointerGone]);
        h.idle();
    }

    #[test]
    fn lone_foreground_tab_click_emits_selection_during_a_background_peek() {
        for background_count in [1, 3] {
            for between_frames in [false, true] {
                let mut h = Harness::new(1, 800.0);
                h.background = (0..background_count)
                    .map(|i| BackgroundTabLabel {
                        id: 900 + i,
                        title: "parked task".into(),
                        running: true,
                        attention: false,
                        ..Default::default()
                    })
                    .collect();
                h.active = None;
                h.peeking = Some(900);
                h.frame(Vec::new());
                let pos = h.body(100);
                let mut events = Harness::button(pos, true);
                if between_frames {
                    h.frame(std::mem::take(&mut events));
                    assert_eq!(h.drag.source(), None, "lone tab does not start a drag");
                }
                events.extend(Harness::button(pos, false));
                let out = h.frame(events);
                assert_eq!(out.selected_tab, Some(100));
                assert_eq!(out.park_tab, None);
                assert_eq!(out.close_tab, None);
                assert_eq!(out.reordered_tab, None);
                assert_eq!(out.unpark_tab, None);
                assert!(
                    !h.drag.suppress_clicks(),
                    "no cancelled drag swallows the click"
                );
                h.idle();
            }
        }
    }

    #[test]
    fn titlebar_window_drag_is_reserved_for_empty_chrome_not_painted_controls() {
        for count in [1, 3, 8] {
            let mut h = Harness::new(count, 380.0);
            if count == 8 {
                h.strip.scroll_offset = 100.0;
                h.frame(Vec::new());
            }
            for &(target, rect) in &h.strip.targets {
                let (x, y) = ((rect[0] + rect[2]) * 0.5, (rect[1] + rect[3]) * 0.5);
                assert!(
                    !tabbar::is_titlebar_drag(
                        x,
                        y,
                        h.width,
                        h.config.height,
                        &h.config,
                        target,
                        h.background.len()
                    ),
                    "{target:?}: {rect:?}"
                );
            }
            // The top inset and both side margins are real empty chrome,
            // unlike the controls or macOS traffic-light reserve.
            let side_inset = h.config.inset_x * 0.5;
            let mid_y = h.config.height * 0.5;
            for pos in [
                pos2(150.0, 2.0),
                pos2(tabbar::TRAFFIC_LIGHTS_WIDTH_POINTS + side_inset, mid_y),
                pos2(h.width - side_inset, mid_y),
            ] {
                let target = h.strip.target_at(pos.x, pos.y);
                assert_eq!(target, StripTarget::Empty);
                assert!(tabbar::is_titlebar_drag(
                    pos.x,
                    pos.y,
                    h.width,
                    h.config.height,
                    &h.config,
                    target,
                    h.background.len()
                ));
            }
        }
    }

    #[test]
    fn a_tab_press_keeps_its_owner_when_the_pointer_crosses_empty_titlebar_chrome() {
        let mut h = Harness::new(3, 800.0);
        let from = h.body(110);
        h.frame(Harness::button(from, true));
        h.frame(vec![Event::PointerMoved(pos2(from.x + 30.0, 2.0))]);
        assert_eq!(h.drag.source(), Some(110));
        assert!(h.drag.captures_pointer());
        assert!(h.drag.dragging());
        assert_eq!(h.strip.target_at(from.x + 30.0, 2.0), StripTarget::Empty);
        // It is still the original tab gesture; returning to the row commits
        // that tab, while a release in the empty inset cancels the reorder.
        let to = h.body(120);
        let out = h.frame(Harness::button(to, false));
        assert_eq!(out.reordered_tab, Some(TabMove { id: 110, to: 2 }));
        h.idle();
    }

    #[test]
    fn drag_previews_neighbours_then_emits_one_stable_drop_in_either_direction() {
        for (id, destination) in [(100, 2), (120, 0)] {
            let mut h = Harness::new(3, 800.0);
            h.active = Some(1);
            let from = h.body(id);
            let to = h.body(if destination == 2 { 120 } else { 100 });
            let neighbour_left = h.rect(110)[0];
            h.frame(Harness::button(from, true));
            let out = h.frame(vec![Event::PointerMoved(to)]);
            assert_eq!(out.reordered_tab, None, "preview does not commit");
            assert_eq!(
                h.tabs[h.active.unwrap()].id,
                id,
                "drag activates the source"
            );
            assert_eq!(
                h.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>(),
                [100, 110, 120]
            );
            assert_ne!(h.rect(110)[0], neighbour_left, "neighbour makes room");
            let out = h.frame(Harness::button(to, false));
            assert_eq!(
                out.reordered_tab,
                Some(TabMove {
                    id,
                    to: destination
                })
            );
            assert_eq!(out.selected_tab, None, "drop is not also a click");
            assert_eq!(out.close_tab, None);
            assert_eq!(out.park_tab, None);
            assert!(!out.new_tab);
            assert_eq!(h.frame(Vec::new()).reordered_tab, None);
            h.idle();
        }
    }

    #[test]
    fn a_complete_native_drag_between_two_frames_is_not_lost() {
        let mut h = Harness::new(3, 800.0);
        let from = h.body(100);
        let to = h.body(120);
        let mut events = Harness::button(from, true);
        events.extend(Harness::button(to, false));
        let out = h.frame(events);
        assert_eq!(out.reordered_tab, Some(TabMove { id: 100, to: 2 }));
        assert_eq!(out.selected_tab, None);
        h.idle();
    }

    #[test]
    fn close_park_and_plus_presses_cannot_become_reorders() {
        let mut h = Harness::new(3, 800.0);
        let rect = h.rect(100);
        let p = tabbar::plus_rect(h.width, h.background.len(), &h.config);
        for from in [
            pos2(rect[0] + 8.0, 20.0),
            h.park(100),
            pos2(p[0] + 10.0, p[1] + 10.0),
        ] {
            h.frame(Harness::button(from, true));
            let to = h.body(120);
            h.frame(vec![Event::PointerMoved(to)]);
            assert!(!h.drag.dragging());
            let out = h.frame(Harness::button(to, false));
            assert_eq!(out.reordered_tab, None);
            assert_eq!(out.close_tab, None);
            assert_eq!(out.park_tab, None);
            assert!(!out.new_tab);
        }
        h.idle();
    }

    #[test]
    fn escape_source_exit_and_outside_release_cancel_without_a_click() {
        for cancellation in 0..4 {
            let mut h = Harness::new(3, 800.0);
            let from = h.body(100);
            let to = h.body(120);
            h.frame(Harness::button(from, true));
            h.frame(vec![Event::PointerMoved(to)]);
            let release = match cancellation {
                0 => {
                    h.drag.cancel();
                    to
                }
                1 => {
                    h.tabs.remove(0);
                    h.active = Some(0);
                    to
                }
                2 => pos2(to.x, 100.0),
                _ => {
                    h.drag.focus_lost();
                    to
                }
            };
            h.frame(Vec::new());
            let out = h.frame(Harness::button(release, false));
            assert_eq!(out.reordered_tab, None);
            assert_eq!(out.selected_tab, None);
            assert_eq!(out.close_tab, None);
            assert_eq!(out.park_tab, None);
            assert!(!out.new_tab);
            h.idle();
        }
    }

    #[test]
    fn neighbour_exit_and_resize_keep_the_source_identity_not_its_old_index() {
        let mut h = Harness::new(4, 800.0);
        let from = h.body(120);
        h.frame(Harness::button(from, true));
        h.frame(vec![Event::PointerMoved(from + egui::vec2(-10.0, 0.0))]);
        h.tabs.remove(0);
        h.width = 700.0;
        h.frame(Vec::new());
        assert_eq!(h.drag.source(), Some(120));
        let leading = tabbar::leading_inset_points(&h.config);
        let out = h.frame(Harness::button(pos2(leading + 50.0, 20.0), false));
        assert_eq!(out.reordered_tab, Some(TabMove { id: 120, to: 0 }));
        h.idle();
    }

    #[test]
    fn overflow_edges_scroll_only_while_held_and_hit_rects_stay_clipped() {
        let mut h = Harness::new(8, 380.0);
        let from = h.body(100);
        let leading = tabbar::leading_inset_points(&h.config);
        let available = tabbar::container_width_points(h.width, h.background.len(), &h.config);
        let to = pos2(leading + available - 1.0, 20.0);
        h.frame(Harness::button(from, true));
        h.frame(vec![Event::PointerMoved(to)]);
        for _ in 0..200 {
            h.frame(Vec::new());
        }
        let max = h.config.min_tab_width * 8.0 - available;
        assert!(
            (h.strip.scroll_offset - max).abs() < 0.1,
            "reached the final tab"
        );
        for (target, rect) in &h.strip.targets {
            if *target != StripTarget::NewTab {
                assert!(
                    rect[0] >= leading && rect[2] <= leading + available,
                    "{target:?}: {rect:?}"
                );
            }
        }
        assert!(h.strip.source_at(leading - 1.0, 20.0).is_none());
        assert_eq!(
            h.strip.target_at(leading + available + 1.0, 20.0),
            StripTarget::Empty
        );
        let out = h.frame(Harness::button(to, false));
        assert_eq!(out.reordered_tab, Some(TabMove { id: 100, to: 7 }));
        let offset = h.strip.scroll_offset;
        h.idle();
        assert_eq!(h.strip.scroll_offset, offset);
    }

    #[test]
    fn wheel_still_scrolls_the_strip_without_dragging_or_focus() {
        let mut h = Harness::new(8, 380.0);
        let pos = h.body(100);
        h.frame(vec![
            Event::PointerMoved(pos),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(-80.0, 0.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        for _ in 0..100 {
            h.frame(Vec::new());
        }
        assert!(h.strip.scroll_offset > 0.0);
        assert!(!h.drag.dragging());
        h.idle();
    }

    #[test]
    fn tray_badge_and_popover_emit_actions_without_taking_keyboard_focus() {
        let mut h = Harness::new(2, 800.0);
        h.background = vec![BackgroundTabLabel {
            id: 900,
            title: "cargo watch".into(),
            running: true,
            attention: false,
            ..Default::default()
        }];
        h.frame(Vec::new());
        let tray = tabbar::tray_rect(h.width, h.background.len(), &h.config).unwrap();
        let tray_pos = pos2(tray[0] + tray[2] * 0.5, tray[1] + tray[3] * 0.5);
        assert_eq!(
            h.strip.target_at(tray_pos.x, tray_pos.y),
            StripTarget::BackgroundTray
        );
        assert!(h.strip.source_at(tray_pos.x, tray_pos.y).is_none());

        h.frame(Harness::button(tray_pos, true));
        let out = h.frame(Harness::button(tray_pos, false));
        assert!(out.toggle_popover);
        assert_eq!(out.selected_tab, None);

        h.popover_open = true;
        for _ in 0..5 {
            h.frame(Vec::new());
        }
        let r = h.strip.popover_rect.expect("popover painted while open");
        assert!(h.strip.popover_contains(r[0] + 20.0, r[1] + 20.0));
        assert!(!h.strip.popover_contains(r[0] - 4.0, r[1] + 20.0));

        let row = pos2(r[0] + 30.0, r[1] + 16.0);
        h.frame(Harness::button(row, true));
        let out = h.frame(Harness::button(row, false));
        assert_eq!(out.peek_tab, Some(900));

        let unpark = pos2(r[2] - 36.0, r[1] + 16.0);
        h.frame(Harness::button(unpark, true));
        let out = h.frame(Harness::button(unpark, false));
        assert_eq!(out.unpark_tab, Some(900));

        let close = pos2(r[2] - 16.0, r[1] + 16.0);
        h.frame(Harness::button(close, true));
        let out = h.frame(Harness::button(close, false));
        assert_eq!(out.close_tab, Some(900));
        assert_eq!(h.ctx.memory(|m| m.focused()), None);
    }

    #[test]
    fn context_menu_emits_stable_actions_ignores_disabled_and_secondary_clicks_and_settles() {
        let mut h = Harness::new(3, 800.0);
        let target_id = 110;
        let full_menu = TabContextMenuView {
            tab_id: target_id,
            pos: [240.0, 22.0],
            can_move_left: true,
            can_move_right: true,
            has_path: true,
            can_split_right: true,
            can_split_down: true,
            can_close_others: true,
            can_close_right: true,
            park_shortcut: Some("⌘B".into()),
        };
        h.context_menu = Some(full_menu.clone());
        for _ in 0..4 {
            h.frame(Vec::new());
        }
        let rect = h.strip.menu_rect.expect("context menu painted while open");
        assert!(h.strip.menu_contains(rect[0] + 12.0, rect[1] + 12.0));
        assert!(!h.strip.menu_contains(rect[0] - 4.0, rect[1] + 12.0));
        assert!(painted_texts(&h).iter().any(|t| t == "⌘B"));

        // Secondary press/release over the top item must not activate it.
        let top_item = text_rect(&h, "Duplicate Tab").center();
        h.frame(vec![
            Event::PointerMoved(top_item),
            Event::PointerButton {
                pos: top_item,
                button: PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        let out = h.frame(vec![
            Event::PointerMoved(top_item),
            Event::PointerButton {
                pos: top_item,
                button: PointerButton::Secondary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        assert_eq!(out.context_action, None);

        // Every enabled item emits its exact action with the stable tab ID.
        for (label, expected) in [
            ("Duplicate Tab", TabContextAction::Duplicate(target_id)),
            ("Split Right", TabContextAction::SplitRight(target_id)),
            ("Split Down", TabContextAction::SplitDown(target_id)),
            ("Send to Background", TabContextAction::Park(target_id)),
            ("Move Left", TabContextAction::MoveLeft(target_id)),
            ("Move Right", TabContextAction::MoveRight(target_id)),
            ("Copy Path", TabContextAction::CopyPath(target_id)),
            ("Close Tab", TabContextAction::Close(target_id)),
            ("Close Other Tabs", TabContextAction::CloseOthers(target_id)),
            (
                "Close Tabs to the Right",
                TabContextAction::CloseToRight(target_id),
            ),
        ] {
            let pos = text_rect(&h, label).center();
            h.frame(Harness::button(pos, true));
            let out = h.frame(Harness::button(pos, false));
            assert_eq!(out.context_action, Some(expected), "{label}");
            assert_eq!(out.selected_tab, None);
            assert_eq!(out.close_tab, None);
            assert_eq!(out.park_tab, None);
        }

        // Settles with no focus and no ongoing repaint timer.
        h.time += 1.0;
        h.idle();

        // Disabled items emit nothing when clicked.
        h.context_menu = Some(TabContextMenuView {
            tab_id: target_id,
            pos: [240.0, 22.0],
            can_move_left: false,
            can_move_right: false,
            has_path: false,
            can_split_right: false,
            can_split_down: false,
            can_close_others: false,
            can_close_right: false,
            park_shortcut: None,
        });
        h.frame(Vec::new());
        for label in [
            "Split Right",
            "Split Down",
            "Move Left",
            "Move Right",
            "Copy Path",
            "Close Other Tabs",
            "Close Tabs to the Right",
        ] {
            let pos = text_rect(&h, label).center();
            h.frame(Harness::button(pos, true));
            let out = h.frame(Harness::button(pos, false));
            assert_eq!(out.context_action, None, "disabled {label}");
        }

        // Closing clears the recorded menu rect.
        h.context_menu = None;
        h.frame(Vec::new());
        assert_eq!(h.strip.menu_rect, None);
        assert!(!h.strip.menu_contains(rect[0] + 12.0, rect[1] + 12.0));
        h.idle();
    }

    #[test]
    fn context_menu_overlapping_tab_strip_absorbs_clicks_and_clamps_in_small_windows() {
        let mut h = Harness::new(3, 800.0);
        // Anchor directly over tab 110's close box / body inside the tab bar.
        let tab_rect = h.rect(110);
        let overlap = pos2(tab_rect[0] + 8.0, (tab_rect[1] + tab_rect[3]) * 0.5);
        h.context_menu = Some(TabContextMenuView {
            tab_id: 110,
            pos: [overlap.x - 10.0, overlap.y - 10.0],
            can_move_left: false,
            can_move_right: true,
            has_path: false,
            can_split_right: true,
            can_split_down: true,
            can_close_others: true,
            can_close_right: true,
            park_shortcut: None,
        });
        for _ in 0..4 {
            h.frame(Vec::new());
        }
        assert!(
            h.strip.menu_contains(overlap.x, overlap.y),
            "menu covers the underlying tab control"
        );
        // Clicking the overlapping menu top area does not click the tab or ×
        // underneath and never starts a drag.
        h.frame(Harness::button(overlap, true));
        assert!(!h.drag.captures_pointer());
        let out = h.frame(Harness::button(overlap, false));
        assert_eq!(out.close_tab, None);
        assert_eq!(out.selected_tab, None);
        assert_eq!(out.park_tab, None);

        // Even when a disabled menu row sits directly over a tab's × button,
        // clicking it emits neither a menu action nor an underlying close/select.
        h.config.height = 140.0;
        h.frame(Vec::new());
        let disabled_pos = text_rect(&h, "Move Left").center();
        assert!(h.strip.menu_contains(disabled_pos.x, disabled_pos.y));
        h.frame(Harness::button(disabled_pos, true));
        assert!(!h.drag.captures_pointer());
        let out = h.frame(Harness::button(disabled_pos, false));
        assert_eq!(out.context_action, None);
        assert_eq!(out.close_tab, None);
        assert_eq!(out.selected_tab, None);
        assert_eq!(out.park_tab, None);
        h.config.height = TabbarConfig::default().height;

        // Right-clicking near the right/bottom edge of a compact window keeps
        // the painted menu inside the viewport.
        h.width = 360.0;
        h.height = 340.0;
        h.context_menu = Some(TabContextMenuView {
            tab_id: 110,
            pos: [350.0, 330.0],
            can_move_left: true,
            can_move_right: true,
            has_path: true,
            can_split_right: true,
            can_split_down: true,
            can_close_others: true,
            can_close_right: true,
            park_shortcut: None,
        });
        for _ in 0..4 {
            h.frame(Vec::new());
        }
        let r = h.strip.menu_rect.expect("clamped menu rect");
        assert!(r[0] >= 0.0 && r[2] <= h.width + 1.0, "{r:?}");
        assert!(r[1] >= 0.0 && r[3] <= h.height + 1.0, "{r:?}");
        h.time += 1.0;
        h.idle();
    }

    #[test]
    fn strip_hover_card_paints_full_details_clamps_and_settles_without_focus() {
        let mut h = Harness::new(3, 800.0);
        h.hover_card = Some(TabHoverCardView {
            anchor: HoverAnchor::Strip(110),
            title: "cargo | ~/dev/perso/cometty/src/renderer/tabbar_ui".into(),
            command: Some("cargo test --locked".into()),
            running: true,
            attention: false,
            cpu_text: Some("42.5%".into()),
            ram_text: Some("248 MB".into()),
            process_count: 5,
            truncated: false,
        });
        for _ in 0..4 {
            h.frame(Vec::new());
        }
        let card_rect = h.strip.hover_card_rect.expect("hover card painted");
        let tab_rect = h.rect(110);
        assert!(
            card_rect[1] >= h.config.height,
            "anchored below strip: {card_rect:?}"
        );
        assert!(
            card_rect[0] >= 0.0 && card_rect[2] <= h.width + 1.0,
            "{card_rect:?}"
        );
        let tab_center = (tab_rect[0] + tab_rect[2]) * 0.5;
        let card_center = (card_rect[0] + card_rect[2]) * 0.5;
        assert!(
            (card_center - tab_center).abs() < 1.0,
            "card centered under tab: card={card_rect:?} (cx={card_center}), tab={tab_rect:?} (cx={tab_center})"
        );
        let text_font_size = |h: &Harness, wanted: &str| -> f32 {
            h.shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.job.text == wanted => {
                        Some(text.galley.job.sections[0].format.font_id.size)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{wanted:?} not painted: {:?}", painted_texts(h)))
        };
        let style = h.ctx.global_style();
        let body_size = egui::TextStyle::Body.resolve(&style).size;
        let small_size = egui::TextStyle::Small.resolve(&style).size;
        assert_eq!(
            text_font_size(&h, "cargo | ~/dev/perso/cometty/src/renderer/tabbar_ui"),
            body_size,
            "title keeps Body font size"
        );
        assert!(
            HOVER_CARD_DETAIL_FONT_SIZE > small_size && HOVER_CARD_DETAIL_FONT_SIZE < body_size
        );
        for detail in [
            "cargo test --locked",
            "CPU",
            "42.5%",
            "RAM",
            "248 MB",
            "5 procs",
        ] {
            assert_eq!(
                text_font_size(&h, detail),
                HOVER_CARD_DETAIL_FONT_SIZE,
                "{detail:?} uses bumped detail font size"
            );
        }
        // Settles cleanly with zero keyboard focus and no ongoing repaint timer.
        h.time += 1.0;
        h.idle();

        // Worst-case stats row fits inside HOVER_CARD_WIDTH without widening off-center.
        h.hover_card = Some(TabHoverCardView {
            anchor: HoverAnchor::Strip(110),
            title: "cargo".into(),
            command: Some("cargo test --locked".into()),
            running: true,
            attention: false,
            cpu_text: Some("340%".into()),
            ram_text: Some("128.4 GB".into()),
            process_count: 256,
            truncated: true,
        });
        for _ in 0..4 {
            h.frame(Vec::new());
        }
        let wide_stats = h.strip.hover_card_rect.expect("worst-case stats card");
        assert!(
            wide_stats[2] - wide_stats[0] <= tabbar::HOVER_CARD_WIDTH + 1.0,
            "worst-case stats do not widen card: {wide_stats:?}"
        );
        let wide_center = (wide_stats[0] + wide_stats[2]) * 0.5;
        assert!(
            (wide_center - tab_center).abs() < 1.0,
            "worst-case card stays centered: card={wide_stats:?}, tab={tab_rect:?}"
        );
        assert_eq!(
            text_font_size(&h, "256+ procs"),
            HOVER_CARD_DETAIL_FONT_SIZE
        );

        // Compact window still keeps the card inside the viewport.
        h.width = 320.0;
        h.height = 240.0;
        for _ in 0..4 {
            h.frame(Vec::new());
        }
        let r = h.strip.hover_card_rect.expect("clamped strip card");
        assert!(r[0] >= 0.0 && r[2] <= h.width + 1.0, "{r:?}");
        assert!(r[1] >= 0.0 && r[3] <= h.height + 1.0, "{r:?}");
        h.time += 1.0;
        h.idle();
    }

    #[test]
    fn popover_hover_card_anchors_left_of_popover_and_excludes_row_action_buttons() {
        let mut h = Harness::new(2, 800.0);
        h.background = vec![
            BackgroundTabLabel {
                id: 900,
                title: "dev server".into(),
                running: true,
                attention: false,
                ..Default::default()
            },
            BackgroundTabLabel {
                id: 901,
                title: "watcher".into(),
                running: false,
                attention: true,
                ..Default::default()
            },
        ];
        h.popover_open = true;
        for _ in 0..4 {
            h.frame(Vec::new());
        }
        let popover = h.strip.popover_rect.expect("popover painted");
        // Row body hits the parked tab id; right-hand ↑ and × buttons do not.
        assert_eq!(
            h.strip.popover_row_at(popover[0] + 30.0, popover[1] + 16.0),
            Some(900)
        );
        assert_eq!(
            h.strip.popover_row_at(popover[2] - 30.0, popover[1] + 16.0),
            None
        );
        assert_eq!(
            h.strip.popover_row_at(popover[2] - 10.0, popover[1] + 16.0),
            None
        );

        h.hover_card = Some(TabHoverCardView {
            anchor: HoverAnchor::Popover(900),
            title: "npm | ~/dev/app".into(),
            command: Some("node vite --port 5173".into()),
            running: true,
            attention: false,
            cpu_text: Some("3.2%".into()),
            ram_text: Some("182 MB".into()),
            process_count: 2,
            truncated: false,
        });
        for _ in 0..4 {
            h.frame(Vec::new());
        }
        let card = h.strip.hover_card_rect.expect("popover hover card painted");
        assert!(
            card[2] <= popover[0] + 1.0,
            "wide window places card left of popover: card={card:?}, popover={popover:?}"
        );
        let texts = painted_texts(&h);
        assert!(
            texts.iter().any(|t| t.contains("node vite --port 5173")),
            "{texts:?}"
        );
        assert!(texts.iter().any(|t| t == "3.2%"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "182 MB"), "{texts:?}");
        h.time += 1.0;
        h.idle();

        // Clicking a popover row still emits peek even while a hover card is visible.
        let row = pos2(popover[0] + 30.0, popover[1] + 16.0);
        h.frame(Harness::button(row, true));
        let out = h.frame(Harness::button(row, false));
        assert_eq!(out.peek_tab, Some(900));
        h.idle();
    }
}
