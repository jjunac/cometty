//! Read-only theme preview card and 1-click theme buttons for Settings → Theme.
//!
//! Drawn inside the settings overlay's single egui pass using only the
//! selected [`Theme`]'s sRGB colors. Purely passive: never mutates config,
//! never touches terminal shaping caches, and never steals keyboard focus.

use crate::theme::{Rgb, Theme};

/// Display names for the 16 ANSI palette slots (`palette[0..16]`).
const ANSI_NAMES: [&str; 16] = [
    "Black",
    "Red",
    "Green",
    "Yellow",
    "Blue",
    "Magenta",
    "Cyan",
    "White",
    "Bright black",
    "Bright red",
    "Bright green",
    "Bright yellow",
    "Bright blue",
    "Bright magenta",
    "Bright cyan",
    "Bright white",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpanFg {
    Default,
    Dimmed,
    Ansi(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpanBg {
    None,
    Selection,
    SearchMatch,
    SearchActive,
}

#[derive(Clone, Copy, Debug)]
struct Span {
    text: &'static str,
    fg: SpanFg,
    bg: SpanBg,
    link: bool,
}

const fn span(text: &'static str, fg: SpanFg) -> Span {
    Span {
        text,
        fg,
        bg: SpanBg::None,
        link: false,
    }
}

const fn span_bg(text: &'static str, fg: SpanFg, bg: SpanBg) -> Span {
    Span {
        text,
        fg,
        bg,
        link: false,
    }
}

const fn span_link(text: &'static str, fg: SpanFg) -> Span {
    Span {
        text,
        fg,
        bg: SpanBg::None,
        link: true,
    }
}

/// Concise hardcoded terminal transcript (every line ≤ 48 chars so it fits
/// cleanly even at the Settings dialog's `MIN_SIZE`). Exercises ANSI normal
/// and bright colors, dim text, selection, search highlights, link underline,
/// and a trailing prompt with a block cursor.
const SAMPLE_LINES: &[&[Span]] = &[
    &[
        span("dev@cometty", SpanFg::Ansi(2)),
        span(":", SpanFg::Default),
        span("~/app", SpanFg::Ansi(4)),
        span(" ", SpanFg::Default),
        span("(main)", SpanFg::Ansi(5)),
        span(" $ ", SpanFg::Dimmed),
        span("cargo test ", SpanFg::Default),
        span("--lib", SpanFg::Ansi(6)),
    ],
    &[
        span("   Compiling", SpanFg::Ansi(10)),
        span(" cometty ", SpanFg::Default),
        span("v0.3.2", SpanFg::Ansi(14)),
        span(" ", SpanFg::Default),
        span("(0.42s)", SpanFg::Ansi(8)),
    ],
    &[
        span("test ", SpanFg::Default),
        span_bg("theme", SpanFg::Default, SpanBg::SearchActive),
        span("::palette ... ", SpanFg::Default),
        span("ok", SpanFg::Ansi(2)),
        span("   ", SpanFg::Default),
        span_link("src/theme.rs:42", SpanFg::Default),
    ],
    &[
        span("warn:", SpanFg::Ansi(3)),
        span(" unused ", SpanFg::Default),
        span_bg("theme", SpanFg::Default, SpanBg::SearchMatch),
        span("_id   ", SpanFg::Default),
        span("err:", SpanFg::Ansi(1)),
        span(" missing ", SpanFg::Default),
        span("color", SpanFg::Ansi(9)),
    ],
    &[
        span("+", SpanFg::Ansi(2)),
        span(" added ", SpanFg::Ansi(10)),
        span("bright", SpanFg::Ansi(11)),
        span("  ", SpanFg::Default),
        span("-", SpanFg::Ansi(1)),
        span(" removed", SpanFg::Ansi(9)),
        span("  ", SpanFg::Default),
        span("~ ", SpanFg::Ansi(13)),
        span_bg("selected text", SpanFg::Default, SpanBg::Selection),
    ],
    &[
        span("info:", SpanFg::Ansi(12)),
        span(" ", SpanFg::Default),
        span("white", SpanFg::Ansi(7)),
        span("  ", SpanFg::Default),
        span("bright", SpanFg::Ansi(15)),
        span("  ", SpanFg::Default),
        span("dimmed output", SpanFg::Dimmed),
    ],
    &[
        span("dev@cometty", SpanFg::Ansi(2)),
        span(":", SpanFg::Default),
        span("~/app", SpanFg::Ansi(4)),
        span(" $ ", SpanFg::Default),
    ],
];

const CARD_RADIUS: u8 = 6;
const HEADER_HEIGHT: f32 = 24.0;
const BODY_PAD_X: f32 = 10.0;
const BODY_PAD_Y: f32 = 8.0;
const LINE_SPACING: f32 = 2.0;
const SCROLLBAR_GUTTER: f32 = 10.0;
const SCROLLBAR_WIDTH: f32 = 4.0;
const PALETTE_PAD_Y: f32 = 7.0;
const SWATCH_HEIGHT: f32 = 13.0;
const SWATCH_ROW_GAP: f32 = 4.0;
const SWATCH_COL_GAP: f32 = 4.0;
const PALETTE_LABEL_WIDTH: f32 = 44.0;
const MONO_FONT_SIZE: f32 = 11.5;

/// Resolve the built-in theme to preview for a configured theme name.
pub(crate) fn resolve_preview_theme(name: &str) -> Option<Theme> {
    Theme::from_name(name)
}

fn format_hex(rgb: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb.r, rgb.g, rgb.b)
}

fn swatch_tooltip(theme: &Theme, index: usize) -> String {
    format!(
        "ANSI {index} · {} · {}",
        ANSI_NAMES[index],
        format_hex(theme.palette[index])
    )
}

/// 1-click selectable button for one built-in theme, with a compact color chip
/// (background + red/green/blue accents) next to its name.
pub(crate) fn theme_button(ui: &mut egui::Ui, name: &str, selected: bool) -> bool {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(name.to_owned(), font, egui::Color32::PLACEHOLDER);
    let pad = egui::vec2(8.0, 4.0);
    let swatch_size = egui::vec2(18.0, 12.0);
    let gap = 6.0;
    let preview = Theme::from_name(name);
    let content_w = if preview.is_some() {
        swatch_size.x + gap + galley.size().x
    } else {
        galley.size().x
    };
    let size = egui::vec2(
        content_w + pad.x * 2.0,
        galley.size().y.max(swatch_size.y) + pad.y * 2.0,
    );
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::CLICK);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            name,
        )
    });

    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact_selectable(&response, selected);
        let radius = egui::CornerRadius::same(5);
        let fill = if selected || response.hovered() {
            visuals.bg_fill
        } else {
            visuals.weak_bg_fill
        };
        let stroke = if selected || response.hovered() {
            visuals.bg_stroke
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke
        };
        let painter = ui.painter();
        painter.rect_filled(rect, radius, fill);
        painter.rect_stroke(rect, radius, stroke, egui::StrokeKind::Inside);

        let mut x = rect.min.x + pad.x;
        if let Some(theme) = preview {
            let swatch_rect = egui::Rect::from_min_size(
                egui::pos2(x, rect.center().y - swatch_size.y * 0.5),
                swatch_size,
            );
            let chip_radius = egui::CornerRadius::same(3);
            painter.rect_filled(swatch_rect, chip_radius, theme.background.as_egui_color());
            painter.rect_stroke(
                swatch_rect,
                chip_radius,
                egui::Stroke::new(1.0, theme.tab_border.as_egui_color()),
                egui::StrokeKind::Inside,
            );
            // Three symmetric vertical accent bars (red, green, blue) inside the 18×12 chip.
            for (i, slot) in [1_usize, 2, 4].into_iter().enumerate() {
                let bar = egui::Rect::from_min_size(
                    egui::pos2(
                        swatch_rect.min.x + 3.0 + (i as f32) * 4.5,
                        swatch_rect.min.y + 3.0,
                    ),
                    egui::vec2(3.0, 6.0),
                );
                painter.rect_filled(
                    bar,
                    egui::CornerRadius::same(1),
                    theme.palette[slot].as_egui_color(),
                );
            }
            x += swatch_size.x + gap;
        }
        let text_pos = egui::pos2(x, rect.center().y - galley.size().y * 0.5);
        painter.galley(text_pos, galley, visuals.text_color());
    }

    response.clicked()
}

/// Paint the read-only theme preview card for `theme_name` (or a short muted
/// note when `theme_name` is not a built-in theme).
pub(crate) fn show_theme_preview(ui: &mut egui::Ui, theme_name: &str, cli_override: bool) {
    let Some(theme) = resolve_preview_theme(theme_name) else {
        ui.label(
            egui::RichText::new("No built-in preview for unknown theme.")
                .small()
                .weak(),
        );
        return;
    };

    let caption = if cli_override {
        format!(
            "Preview: {} (saved selection; live session uses --theme)",
            theme.name
        )
    } else {
        "Preview".to_string()
    };
    ui.label(egui::RichText::new(caption).small().weak());
    ui.add_space(4.0);

    let mono_font = egui::FontId::monospace(MONO_FONT_SIZE);
    let tab_font = egui::FontId::proportional(11.0);
    let label_font = egui::FontId::monospace(10.0);

    let line_galleys: Vec<std::sync::Arc<egui::Galley>> = SAMPLE_LINES
        .iter()
        .map(|spans| {
            let job = build_line_job(spans, &theme, &mono_font);
            ui.painter().layout_job(job)
        })
        .collect();
    let sample_cell = ui.painter().layout_no_wrap(
        "M".to_owned(),
        mono_font.clone(),
        egui::Color32::PLACEHOLDER,
    );
    let cell_w = sample_cell.size().x.max(6.0);
    let default_line_h = sample_cell.size().y.max(13.0);

    let text_block_h: f32 = line_galleys
        .iter()
        .map(|g| g.size().y.max(default_line_h))
        .sum::<f32>()
        + LINE_SPACING * (line_galleys.len().saturating_sub(1) as f32);
    let body_h = BODY_PAD_Y * 2.0 + text_block_h;
    let palette_h = PALETTE_PAD_Y * 2.0 + SWATCH_HEIGHT * 2.0 + SWATCH_ROW_GAP;
    let total_h = HEADER_HEIGHT + body_h + palette_h;

    let width = ui.available_width().max(1.0);
    let (card_rect, _) = ui.allocate_exact_size(egui::vec2(width, total_h), egui::Sense::hover());

    if !ui.is_rect_visible(card_rect) {
        return;
    }

    let bg = theme.background.as_egui_color();
    let fg = theme.foreground.as_egui_color();
    let dim_fg = theme.foreground.dimmed().as_egui_color();
    let border = theme.tab_border.as_egui_color();
    let radius = egui::CornerRadius::same(CARD_RADIUS);

    let painter = ui.painter();
    painter.rect_filled(card_rect, radius, bg);

    // 1. Tiny mock tab strip at the top of the card.
    let header_rect = egui::Rect::from_min_size(card_rect.min, egui::vec2(width, HEADER_HEIGHT));
    paint_chrome_header(ui, header_rect, &theme, &tab_font, fg, dim_fg, border);

    // 2. Sample terminal output body + miniature scrollbar on the right edge.
    let body_rect = egui::Rect::from_min_size(
        egui::pos2(card_rect.min.x, header_rect.max.y),
        egui::vec2(width, body_h),
    );
    paint_terminal_body(
        ui,
        body_rect,
        &theme,
        &line_galleys,
        cell_w,
        default_line_h,
        fg,
    );

    // 3. Compact 2×8 ANSI palette strip at the bottom of the card.
    let palette_rect = egui::Rect::from_min_size(
        egui::pos2(card_rect.min.x, body_rect.max.y),
        egui::vec2(width, palette_h),
    );
    paint_palette_strip(ui, palette_rect, &theme, &label_font, dim_fg, border);

    // Outer border painted last so internal fills stay crisp inside the rounded corner.
    ui.painter().rect_stroke(
        card_rect,
        radius,
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
}

fn paint_chrome_header(
    ui: &egui::Ui,
    header_rect: egui::Rect,
    theme: &Theme,
    tab_font: &egui::FontId,
    fg: egui::Color32,
    dim_fg: egui::Color32,
    border: egui::Color32,
) {
    let painter = ui
        .painter()
        .with_clip_rect(ui.clip_rect().intersect(header_rect));

    let active_galley = painter.layout_no_wrap("zsh | ~/app".to_owned(), tab_font.clone(), fg);
    let inactive_galley = painter.layout_no_wrap("cargo test".to_owned(), tab_font.clone(), dim_fg);

    let pill_pad_x = 8.0;
    let pill_y = header_rect.min.y + 3.0;
    let pill_h = (header_rect.height() - 6.0).max(1.0);
    let pill_rect = egui::Rect::from_min_size(
        egui::pos2(header_rect.min.x + 6.0, pill_y),
        egui::vec2(active_galley.size().x + pill_pad_x * 2.0, pill_h),
    );
    let pill_radius = egui::CornerRadius::same(4);
    painter.rect_filled(pill_rect, pill_radius, theme.tab_active_bg.as_egui_color());
    painter.rect_stroke(
        pill_rect,
        pill_radius,
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        egui::pos2(
            pill_rect.min.x + pill_pad_x,
            pill_rect.center().y - active_galley.size().y * 0.5,
        ),
        active_galley,
        fg,
    );

    let inactive_pos = egui::pos2(
        pill_rect.max.x + 12.0,
        header_rect.center().y - inactive_galley.size().y * 0.5,
    );
    painter.galley(inactive_pos, inactive_galley, dim_fg);

    // Subtle 1px divider separating the tab strip from the terminal canvas.
    let y = header_rect.max.y - 0.5;
    painter.line_segment(
        [
            egui::pos2(header_rect.min.x + 1.0, y),
            egui::pos2(header_rect.max.x - 1.0, y),
        ],
        egui::Stroke::new(1.0, border),
    );
}

fn paint_terminal_body(
    ui: &egui::Ui,
    body_rect: egui::Rect,
    theme: &Theme,
    line_galleys: &[std::sync::Arc<egui::Galley>],
    cell_w: f32,
    default_line_h: f32,
    fg: egui::Color32,
) {
    let text_clip = egui::Rect::from_min_max(
        egui::pos2(body_rect.min.x + BODY_PAD_X, body_rect.min.y),
        egui::pos2(
            (body_rect.max.x - BODY_PAD_X - SCROLLBAR_GUTTER).max(body_rect.min.x + BODY_PAD_X),
            body_rect.max.y,
        ),
    );
    let text_painter = ui
        .painter()
        .with_clip_rect(ui.clip_rect().intersect(text_clip));

    let mut y = body_rect.min.y + BODY_PAD_Y;
    for (idx, galley) in line_galleys.iter().enumerate() {
        let line_h = galley.size().y.max(default_line_h);
        let line_w = galley.size().x;
        let pos = egui::pos2(body_rect.min.x + BODY_PAD_X, y);
        text_painter.galley(pos, galley.clone(), fg);

        // Paint a crisp block cursor after the trailing prompt line.
        if idx + 1 == line_galleys.len() {
            let cursor_rect = egui::Rect::from_min_size(
                egui::pos2(pos.x + line_w, y + 1.0),
                egui::vec2(cell_w, (line_h - 2.0).max(2.0)),
            );
            text_painter.rect_filled(cursor_rect, egui::CornerRadius::ZERO, fg);
        }
        y += line_h + LINE_SPACING;
    }

    // Tiny non-interactive scrollbar track + thumb on the right edge.
    let track_h = (body_rect.height() - BODY_PAD_Y * 2.0).max(4.0);
    let track_x = body_rect.max.x - 4.0 - SCROLLBAR_WIDTH;
    if track_x > body_rect.min.x + BODY_PAD_X {
        let painter = ui
            .painter()
            .with_clip_rect(ui.clip_rect().intersect(body_rect));
        let track_rect = egui::Rect::from_min_size(
            egui::pos2(track_x, body_rect.min.y + BODY_PAD_Y),
            egui::vec2(SCROLLBAR_WIDTH, track_h),
        );
        let thumb_h = (track_h * 0.42).max(8.0).min(track_h);
        let thumb_rect = egui::Rect::from_min_size(
            egui::pos2(track_x, track_rect.min.y + track_h * 0.22),
            egui::vec2(SCROLLBAR_WIDTH, thumb_h),
        );
        let bar_radius = egui::CornerRadius::same(2);
        painter.rect_filled(
            track_rect,
            bar_radius,
            theme.scrollbar_track.as_egui_color(),
        );
        painter.rect_filled(
            thumb_rect,
            bar_radius,
            theme.scrollbar_thumb.as_egui_color(),
        );
    }
}

fn paint_palette_strip(
    ui: &mut egui::Ui,
    palette_rect: egui::Rect,
    theme: &Theme,
    label_font: &egui::FontId,
    dim_fg: egui::Color32,
    border: egui::Color32,
) {
    let painter = ui
        .painter()
        .with_clip_rect(ui.clip_rect().intersect(palette_rect));

    let div_y = palette_rect.min.y + 0.5;
    painter.line_segment(
        [
            egui::pos2(palette_rect.min.x + 1.0, div_y),
            egui::pos2(palette_rect.max.x - 1.0, div_y),
        ],
        egui::Stroke::new(1.0, border),
    );

    let inner_x = palette_rect.min.x + BODY_PAD_X;
    let swatches_x = inner_x + PALETTE_LABEL_WIDTH;
    let swatches_total_w = (palette_rect.max.x - BODY_PAD_X - swatches_x).max(8.0);
    let swatch_w = ((swatches_total_w - SWATCH_COL_GAP * 7.0) / 8.0).max(2.0);
    let swatch_radius = egui::CornerRadius::same(3);

    for (row, (row_label, base)) in [("Normal", 0_usize), ("Bright", 8_usize)]
        .into_iter()
        .enumerate()
    {
        let row_y =
            palette_rect.min.y + PALETTE_PAD_Y + (row as f32) * (SWATCH_HEIGHT + SWATCH_ROW_GAP);

        let label_galley = painter.layout_no_wrap(row_label.to_owned(), label_font.clone(), dim_fg);
        painter.galley(
            egui::pos2(
                inner_x,
                row_y + (SWATCH_HEIGHT - label_galley.size().y) * 0.5,
            ),
            label_galley,
            dim_fg,
        );

        for col in 0..8_usize {
            let idx = base + col;
            let rect = egui::Rect::from_min_size(
                egui::pos2(
                    swatches_x + (col as f32) * (swatch_w + SWATCH_COL_GAP),
                    row_y,
                ),
                egui::vec2(swatch_w, SWATCH_HEIGHT),
            );
            painter.rect_filled(rect, swatch_radius, theme.palette[idx].as_egui_color());
            painter.rect_stroke(
                rect,
                swatch_radius,
                egui::Stroke::new(1.0, border),
                egui::StrokeKind::Inside,
            );
            let resp = ui.interact(
                rect,
                ui.make_persistent_id(("theme-preview-swatch", idx)),
                egui::Sense::hover(),
            );
            resp.on_hover_text(swatch_tooltip(theme, idx));
        }
    }
}

fn build_line_job(spans: &[Span], theme: &Theme, font: &egui::FontId) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    for s in spans {
        let color = match s.fg {
            SpanFg::Default => theme.foreground.as_egui_color(),
            SpanFg::Dimmed => theme.foreground.dimmed().as_egui_color(),
            SpanFg::Ansi(idx) => theme.ansi(idx).as_egui_color(),
        };
        let background = match s.bg {
            SpanBg::None => egui::Color32::TRANSPARENT,
            SpanBg::Selection => theme.selection.as_egui_color(),
            SpanBg::SearchMatch => theme.search_match.as_egui_color(),
            SpanBg::SearchActive => theme.search_active.as_egui_color(),
        };
        let underline = if s.link {
            egui::Stroke::new(1.0, theme.link.as_egui_color())
        } else {
            egui::Stroke::NONE
        };
        job.append(
            s.text,
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color,
                background,
                underline,
                ..Default::default()
            },
        );
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_lines_stay_compact_and_cover_theme_features() {
        let mut saw_default = false;
        let mut saw_dimmed = false;
        let mut saw_selection = false;
        let mut saw_search_match = false;
        let mut saw_search_active = false;
        let mut saw_link = false;
        let mut ansi_seen = [false; 16];

        for (i, line) in SAMPLE_LINES.iter().enumerate() {
            let chars: usize = line.iter().map(|s| s.text.chars().count()).sum();
            assert!(
                chars <= 48,
                "sample line {i} is {chars} chars; keep <= 48 for MIN_SIZE width"
            );
            for s in *line {
                match s.fg {
                    SpanFg::Default => saw_default = true,
                    SpanFg::Dimmed => saw_dimmed = true,
                    SpanFg::Ansi(idx) => ansi_seen[usize::from(idx)] = true,
                }
                match s.bg {
                    SpanBg::None => {}
                    SpanBg::Selection => saw_selection = true,
                    SpanBg::SearchMatch => saw_search_match = true,
                    SpanBg::SearchActive => saw_search_active = true,
                }
                if s.link {
                    saw_link = true;
                }
            }
        }

        assert!(saw_default);
        assert!(saw_dimmed);
        assert!(saw_selection);
        assert!(saw_search_match);
        assert!(saw_search_active);
        assert!(saw_link);
        // ANSI 1..16 appear directly in the sample text; ANSI 0 (black) is shown
        // in the bordered palette strip so it stays legible on dark backgrounds.
        for (idx, seen) in ansi_seen.iter().enumerate().skip(1) {
            assert!(seen, "ANSI {idx} missing from sample terminal output");
        }
    }

    #[test]
    fn resolve_preview_theme_matches_builtins_and_rejects_unknown() {
        for theme in Theme::all() {
            assert_eq!(resolve_preview_theme(theme.name), Some(*theme));
        }
        assert_eq!(resolve_preview_theme("dark-plus"), Some(Theme::vscode()));
        assert_eq!(resolve_preview_theme("solarized"), None);
    }

    #[test]
    fn swatch_tooltips_include_index_name_and_hex() {
        let theme = Theme::tokyo_night();
        assert_eq!(swatch_tooltip(&theme, 0), "ANSI 0 · Black · #15161E");
        assert_eq!(swatch_tooltip(&theme, 1), "ANSI 1 · Red · #F7768E");
        assert_eq!(
            swatch_tooltip(&theme, 15),
            "ANSI 15 · Bright white · #C0CAF5"
        );
    }

    #[test]
    fn prompt_line_retains_trailing_space_before_block_cursor() {
        let ctx = egui::Context::default();
        let theme = Theme::tokyo_night();
        let font = egui::FontId::monospace(MONO_FONT_SIZE);
        let mut widths = (0.0_f32, 0.0_f32);
        let mut full = ctx.run_ui(egui::RawInput::default(), |ui| {
            let prompt = build_line_job(SAMPLE_LINES.last().unwrap(), &theme, &font);
            let trimmed = build_line_job(
                &[
                    span("dev@cometty", SpanFg::Ansi(2)),
                    span(":", SpanFg::Default),
                    span("~/app", SpanFg::Ansi(4)),
                    span(" $", SpanFg::Default),
                ],
                &theme,
                &font,
            );
            widths = (
                ui.painter().layout_job(prompt).size().x,
                ui.painter().layout_job(trimmed).size().x,
            );
        });
        full.textures_delta.clear();
        assert!(
            widths.0 > widths.1,
            "trailing space width must be preserved before cursor: with_space={}, trimmed={}",
            widths.0,
            widths.1
        );
    }
}
