//! "What's new" window (egui overlay), drawn inside the main egui pass.
//!
//! The model is [`crate::app::whatsnew::WhatsNewWindow`], owned by `App`; the
//! Markdown subset is parsed by [`crate::whatsnew`]. This module only paints
//! it. Like the Logs window it is a centered, movable egui window. Every
//! control added here uses the non-focusable `Sense::CLICK` (a click never
//! takes keyboard focus or IME from the terminal; egui's own title-bar
//! controls behave as in the Logs window). Links are never
//! opened here: a click stores the URL in the window state and the app opens
//! it after the frame through `links::open`'s scheme allowlist.

use crate::app::whatsnew::WhatsNewWindow;
use crate::theme::Theme;
use crate::whatsnew::{self, Block, Inline};

/// Default window size (logical points); the user can resize it.
const DEFAULT_SIZE: egui::Vec2 = egui::vec2(520.0, 420.0);
/// Room kept below the scroll area for the separator and footer buttons.
const FOOTER_HEIGHT: f32 = 44.0;

/// Where the footer controls were painted, for tests.
#[allow(dead_code)] // Read by the tests that click the buttons.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WhatsNewRects {
    pub(crate) close: Option<egui::Rect>,
    pub(crate) release: Option<egui::Rect>,
    pub(crate) more: Option<egui::Rect>,
}

/// Draw the window while `window` is `Some`; clicks land in its `closed` and
/// `link` fields for the app to apply after the frame.
pub(crate) fn show_whatsnew(
    ctx: &egui::Context,
    window: &mut WhatsNewWindow,
    theme: Theme,
) -> WhatsNewRects {
    let mut open = true;
    let mut rects = WhatsNewRects::default();
    let title = format!("What's new in Cometty {}", window.view.running);
    egui::Window::new(title)
        .id(egui::Id::new("whatsnew-window"))
        .default_size(DEFAULT_SIZE)
        .default_pos(ctx.viewport_rect().center())
        .pivot(egui::Align2::CENTER_CENTER)
        .resizable(true)
        .collapsible(false)
        .open(&mut open)
        .show(ctx, |ui| {
            rects = body(ui, window, theme);
        });
    // Title-bar `x`.
    if !open {
        window.closed = true;
    }
    rects
}

fn body(ui: &mut egui::Ui, window: &mut WhatsNewWindow, theme: Theme) -> WhatsNewRects {
    let fg = theme.foreground.as_egui_color();
    let scroll_height = (ui.available_height() - FOOTER_HEIGHT).max(60.0);
    egui::ScrollArea::vertical()
        .id_salt("whatsnew-scroll")
        .max_height(scroll_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let sections = window.view.entries.iter().zip(&window.sections);
            for (index, (entry, blocks)) in sections.enumerate() {
                if index > 0 {
                    ui.add_space(10.0);
                    ui.separator();
                }
                ui.label(
                    egui::RichText::new(format!("{}  ·  {}", entry.version, entry.date))
                        .heading()
                        .color(fg),
                );
                for block in blocks {
                    show_block(ui, block, index, fg, &mut window.link);
                }
            }
        });
    ui.add_space(4.0);
    ui.separator();

    let mut rects = WhatsNewRects::default();
    ui.horizontal(|ui| {
        let close = ui.add(egui::Button::new("Close").sense(egui::Sense::CLICK));
        rects.close = Some(close.rect);
        if close.clicked() {
            window.closed = true;
        }
        if let Some(newest) = window.view.entries.first() {
            let release = ui.add(egui::Button::new("View on GitHub").sense(egui::Sense::CLICK));
            rects.release = Some(release.rect);
            if release.clicked() {
                window.link = Some(whatsnew::release_url(newest.version));
            }
        }
        if window.view.more {
            let more =
                ui.add(egui::Button::new("Full changelog on GitHub").sense(egui::Sense::CLICK));
            rects.more = Some(more.rect);
            if more.clicked() {
                window.link = Some(crate::app::menu::RELEASES_URL.to_owned());
            }
        }
    });
    rects
}

fn show_block(
    ui: &mut egui::Ui,
    block: &Block<'_>,
    section: usize,
    fg: egui::Color32,
    link: &mut Option<String>,
) {
    match block {
        Block::Heading(text) | Block::Summary(text) => {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(*text).strong().color(fg));
        }
        Block::Bullet(spans) => {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(egui::RichText::new("•  ").color(fg));
                show_inlines(ui, spans, fg, link);
            });
        }
        Block::Paragraph(spans) => {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                show_inlines(ui, spans, fg, link);
            });
        }
        Block::Details { summary, blocks } => {
            // Collapsed by default: maintenance entries are rarely the point.
            // A click-only toggle, because egui's `CollapsingHeader` is
            // focusable and would take Tab focus from the terminal.
            let id = egui::Id::new(("whatsnew-details", section, *summary));
            let open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
            let arrow = if open { "▾" } else { "▸" };
            let toggle = ui
                .add(
                    egui::Label::new(egui::RichText::new(format!("{arrow} {summary}")).color(fg))
                        .selectable(false)
                        .sense(egui::Sense::CLICK),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if toggle.clicked() {
                ui.data_mut(|d| d.insert_temp(id, !open));
            }
            if open {
                ui.indent(id, |ui| {
                    for block in blocks {
                        show_block(ui, block, section, fg, link);
                    }
                });
            }
        }
    }
}

fn show_inlines(
    ui: &mut egui::Ui,
    spans: &[Inline<'_>],
    fg: egui::Color32,
    link: &mut Option<String>,
) {
    for span in spans {
        match span {
            Inline::Text(text) => {
                ui.add(egui::Label::new(egui::RichText::new(*text).color(fg)).selectable(false));
            }
            Inline::Bold(text) => {
                ui.add(
                    egui::Label::new(egui::RichText::new(*text).strong().color(fg))
                        .selectable(false),
                );
            }
            Inline::Code(text) => {
                ui.add(
                    egui::Label::new(egui::RichText::new(*text).monospace().color(fg))
                        .selectable(false),
                );
            }
            Inline::Link { label, url } => {
                let text = egui::RichText::new(*label)
                    .underline()
                    .color(egui::Color32::from_rgb(110, 160, 255));
                let response = ui
                    .add(
                        egui::Label::new(text)
                            .selectable(false)
                            .sense(egui::Sense::CLICK),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if response.clicked() {
                    *link = Some((*url).to_owned());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::version::Version;
    use crate::whatsnew::{Entry, WhatsNew};

    const SCREEN: egui::Vec2 = egui::vec2(1024.0, 768.0);

    fn v(minor: u64, patch: u64) -> Version {
        Version {
            major: 0,
            minor,
            patch,
        }
    }

    fn window(more: bool) -> WhatsNewWindow {
        WhatsNewWindow::new(
            WhatsNew {
                running: v(3, 5),
                entries: vec![
                    Entry {
                        version: v(3, 5),
                        date: "2026-12-01",
                        body: "### Features\n\n- **theme:** bold is bright, see [docs](https://example.com/d)\n\n<details>\n<summary>Maintenance</summary>\n\n- **ci:** one runner\n\n</details>",
                    },
                    Entry {
                        version: v(3, 4),
                        date: "2026-11-30",
                        body: "- add `zoom`",
                    },
                ],
                more,
            },
            None,
        )
    }

    fn input(events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
            events,
            ..Default::default()
        }
    }

    /// One pass; returns the rects and every text painted.
    fn pass(
        ctx: &egui::Context,
        window: &mut WhatsNewWindow,
        events: Vec<egui::Event>,
    ) -> (WhatsNewRects, Vec<String>) {
        fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                _ => {}
            }
        }
        let mut rects = WhatsNewRects::default();
        let output = ctx.run_ui(input(events), |ui| {
            rects = show_whatsnew(ui.ctx(), window, Theme::default());
        });
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut texts);
        }
        output.drop_without_applying_deltas();
        (rects, texts)
    }

    /// Windows need a layout pass or two before they place and size.
    fn settled(window: &mut WhatsNewWindow) -> (egui::Context, WhatsNewRects, Vec<String>) {
        let ctx = egui::Context::default();
        let mut last = (WhatsNewRects::default(), Vec::new());
        for _ in 0..4 {
            last = pass(&ctx, window, Vec::new());
        }
        (ctx, last.0, last.1)
    }

    fn click(ctx: &egui::Context, window: &mut WhatsNewWindow, pos: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        pass(ctx, window, vec![egui::Event::PointerMoved(pos)]);
        pass(ctx, window, vec![button(true)]);
        pass(ctx, window, vec![button(false)]);
        assert_eq!(ctx.memory(|m| m.focused()), None, "click takes no focus");
    }

    #[test]
    fn paints_every_version_newest_first_with_inline_spans() {
        let mut w = window(false);
        let (_, _, texts) = settled(&mut w);
        let has = |needle: &str| texts.iter().any(|t| t.contains(needle));
        assert!(has("What's new in Cometty 0.3.5"), "{texts:?}");
        assert!(
            has("0.3.5  ·  2026-12-01") && has("0.3.4  ·  2026-11-30"),
            "{texts:?}"
        );
        let newest = texts.iter().position(|t| t.contains("0.3.5  ·")).unwrap();
        let older = texts.iter().position(|t| t.contains("0.3.4  ·")).unwrap();
        assert!(newest < older, "newest first");
        assert!(has("Features") && has("bold is bright") && has("docs") && has("zoom"));
        assert!(has("Close") && has("View on GitHub"), "{texts:?}");
        assert!(
            !has("Full changelog on GitHub"),
            "only when versions were skipped"
        );
    }

    #[test]
    fn maintenance_is_collapsed_by_default() {
        let mut w = window(false);
        let (_, _, texts) = settled(&mut w);
        assert!(texts.iter().any(|t| t.contains("Maintenance")), "{texts:?}");
        assert!(!texts.iter().any(|t| t.contains("one runner")), "{texts:?}");
    }

    #[test]
    fn close_and_the_github_buttons_report_through_the_window_state() {
        let mut w = window(true);
        let (ctx, rects, texts) = settled(&mut w);
        assert!(texts.iter().any(|t| t.contains("Full changelog on GitHub")));

        click(
            &ctx,
            &mut w,
            rects.release.expect("release button").center(),
        );
        assert_eq!(
            w.link.take().as_deref(),
            Some("https://github.com/jjunac/cometty/releases/tag/v0.3.5")
        );
        assert!(!w.closed);

        click(&ctx, &mut w, rects.more.expect("more button").center());
        assert_eq!(
            w.link.take().as_deref(),
            Some("https://github.com/jjunac/cometty/releases")
        );

        click(&ctx, &mut w, rects.close.expect("close button").center());
        assert!(w.closed);
        assert_eq!(w.link, None, "closing opens nothing");
    }

    /// Where `needle` was painted last pass (center of its glyphs).
    fn text_pos(ctx: &egui::Context, w: &mut WhatsNewWindow, needle: &str) -> egui::Pos2 {
        fn find(shape: &egui::Shape, needle: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.text().contains(needle) => {
                    Some(t.visual_bounding_rect().center())
                }
                egui::Shape::Vec(v) => v.iter().find_map(|s| find(s, needle)),
                _ => None,
            }
        }
        let output = ctx.run_ui(input(Vec::new()), |ui| {
            show_whatsnew(ui.ctx(), w, Theme::default());
        });
        let pos = output.shapes.iter().find_map(|c| find(&c.shape, needle));
        output.drop_without_applying_deltas();
        pos.unwrap_or_else(|| panic!("{needle:?} not painted"))
    }

    /// The Maintenance toggle expands and collapses on click without
    /// taking focus (egui's own `CollapsingHeader` would).
    #[test]
    fn the_maintenance_toggle_is_click_only() {
        let mut w = window(false);
        let (ctx, _, _) = settled(&mut w);
        let at = text_pos(&ctx, &mut w, "Maintenance");

        click(&ctx, &mut w, at);
        for _ in 0..2 {
            pass(&ctx, &mut w, Vec::new());
        }
        let (_, texts) = pass(&ctx, &mut w, Vec::new());
        assert!(texts.iter().any(|t| t.contains("one runner")), "{texts:?}");
        assert!(!w.closed && w.link.is_none());

        let at = text_pos(&ctx, &mut w, "Maintenance");
        click(&ctx, &mut w, at);
        let (_, texts) = pass(&ctx, &mut w, Vec::new());
        assert!(!texts.iter().any(|t| t.contains("one runner")), "{texts:?}");
    }

    /// An inline link stores its URL for the app's allowlisted opener; the
    /// window itself opens nothing.
    #[test]
    fn clicking_an_inline_link_stores_its_url() {
        let mut w = window(false);
        let (ctx, _, _) = settled(&mut w);
        let at = text_pos(&ctx, &mut w, "docs");
        click(&ctx, &mut w, at);
        assert_eq!(w.link.as_deref(), Some("https://example.com/d"));
        assert!(!w.closed);
    }
}
