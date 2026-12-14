//! Tab-strip widgets and drag preview. The gesture itself belongs to the app;
//! this module owns only egui layout, hit rects, scroll position and text widths.

mod hover;
mod menu;
mod strip;
mod tray;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::time::Instant;

use crate::progstatus::StatusSummary;
use crate::tabbar::{
    self, BackgroundTabLabel, BadgeKind, StripTarget, TabContextAction, TabContextMenuView,
    TabHoverCardView, TabLabel, TabMove,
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

/// Attention glow outline with a soft outer halo, shared by strip tabs and the
/// background tray badge.
fn paint_glow_outline(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: egui::CornerRadius,
    intensity: f32,
    status: &StatusSummary,
    theme: Theme,
) {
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

/// State dot color for tray badge, background rows, and hover-card command.
fn status_dot_color(attention: bool, running: bool, theme: Theme) -> egui::Color32 {
    if attention {
        theme.palette[3]
    } else if running {
        theme.palette[2]
    } else {
        theme.tab_border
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

    fn prepare_title_cache(&mut self, font: &egui::FontId) {
        if self.title_font.as_ref() != Some(font) || self.title_widths.len() > 512 {
            self.title_widths.clear();
            self.title_font = Some(font.clone());
        }
    }

    fn measure_text(&mut self, painter: &egui::Painter, font: &egui::FontId, text: &str) -> f32 {
        if let Some(width) = self.title_widths.get(text) {
            return *width;
        }
        let width = painter
            .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE)
            .size()
            .x;
        self.title_widths.insert(text.to_owned(), width);
        width
    }
}
