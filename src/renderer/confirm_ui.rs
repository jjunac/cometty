//! Close-confirmation modal dialog (egui overlay), drawn inside the main egui pass.
//!
//! The model is [`crate::app::confirm::ConfirmClose`], owned by `App`; this
//! module paints the backdrop + centered modal card and reports a button click
//! plus painted rects for pointer-repaint gating. Every control uses
//! non-focusable `Sense::CLICK` and labels are non-selectable, so the dialog
//! never leaves stale egui focus or breaks terminal IME handoff when dismissed.

use crate::app::confirm::ConfirmClose;
use crate::theme::{Rgb, Theme};

/// Outer margin between the dialog card and small window edges.
const EDGE_MARGIN: f32 = 16.0;
/// Inner padding inside the dialog frame (each side, logical points).
const CARD_INNER_MARGIN: i8 = 16;
/// Preferred horizontal bounds of the centered dialog card (logical points).
const CARD_MIN_WIDTH: f32 = 320.0;
const CARD_MAX_WIDTH: f32 = 440.0;
/// Maximum height of the running-jobs scroll area before scrolling kicks in.
const JOB_LIST_MAX_HEIGHT: f32 = 160.0;
/// Button padding around its label.
const BUTTON_PAD: egui::Vec2 = egui::vec2(12.0, 5.0);

/// User choice from the confirmation modal, applied by `App` after the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConfirmAction {
    Confirm,
    Cancel,
}

/// Interactive/scrollable modal element under the pointer, for hover repaint
/// gating (moving over static text or the backdrop requests zero repaints).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ConfirmTarget {
    Backdrop,
    Body,
    /// Scrollable running-jobs list (only reported when the list has enough
    /// rows that scrollbars/wheel hover can change).
    JobList,
    Cancel,
    Confirm,
}

/// Painted rects (logical points) from the last pass. Empty when closed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ConfirmRects {
    pub(crate) body: Option<egui::Rect>,
    pub(crate) job_list: Option<egui::Rect>,
    pub(crate) cancel: Option<egui::Rect>,
    pub(crate) confirm: Option<egui::Rect>,
    pub(crate) list_scrollable: bool,
}

impl ConfirmRects {
    /// Element at `pos` (logical points), interactive buttons first.
    pub(crate) fn target_at(&self, pos: egui::Pos2) -> ConfirmTarget {
        let hit = |rect: Option<egui::Rect>| rect.is_some_and(|r| r.contains(pos));
        if hit(self.confirm) {
            ConfirmTarget::Confirm
        } else if hit(self.cancel) {
            ConfirmTarget::Cancel
        } else if self.list_scrollable && hit(self.job_list) {
            ConfirmTarget::JobList
        } else if hit(self.body) {
            ConfirmTarget::Body
        } else {
            ConfirmTarget::Backdrop
        }
    }
}

fn lerp_rgb(a: Rgb, b: Rgb, t: f32) -> egui::Color32 {
    let mix = |x: u8, y: u8| -> u8 {
        ((x as f32) + ((y as f32) - (x as f32)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    egui::Color32::from_rgb(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b))
}

fn text_line(ui: &mut egui::Ui, text: egui::RichText) {
    ui.add(egui::Label::new(text).selectable(false).wrap());
}

fn modal_button(
    ui: &mut egui::Ui,
    target: ConfirmTarget,
    label: &str,
    destructive: bool,
    theme: Theme,
) -> (bool, egui::Rect) {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let fg = theme.foreground.as_egui_color();
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, egui::Color32::PLACEHOLDER);
    let size = galley.size() + 2.0 * BUTTON_PAD;
    let (_, rect) = ui.allocate_space(size);
    let response = ui.interact(
        rect,
        egui::Id::new(("confirm-close", target)),
        egui::Sense::CLICK,
    );
    let hovered = response.hovered();
    let danger = theme.ansi(1);
    let (fill, stroke_color, text_color) = if destructive {
        let fill = lerp_rgb(theme.background, danger, if hovered { 0.44 } else { 0.28 });
        (fill, danger.as_egui_color(), fg)
    } else {
        let fill = if hovered {
            theme.tab_active_bg.as_egui_color().gamma_multiply(0.6)
        } else {
            egui::Color32::TRANSPARENT
        };
        let text = if hovered { fg } else { fg.gamma_multiply(0.8) };
        (fill, theme.tab_border.as_egui_color(), text)
    };
    let radius = egui::CornerRadius::same(5);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(
        rect,
        radius,
        egui::Stroke::new(1.0, stroke_color),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.min + BUTTON_PAD, galley, text_color);
    (response.clicked(), rect)
}

/// Paint the close-confirmation backdrop and centered modal card.
/// Painted at `Order::Tooltip` so it stacks above Settings, Logs, Find bar,
/// Tab bar, Scrollbar, and Update notice.
pub(crate) fn show_confirm_close(
    ctx: &egui::Context,
    confirm: &ConfirmClose,
    theme: Theme,
) -> (Option<ConfirmAction>, ConfirmRects) {
    let viewport = ctx.viewport_rect();
    // Full-viewport scrim absorbing pointer presses/drags so controls behind
    // the modal (Settings, Logs, Find bar) cannot be clicked through it.
    egui::Area::new(egui::Id::new("confirm-close-backdrop"))
        .fixed_pos(viewport.min)
        .order(egui::Order::Tooltip)
        .show(ctx, |ui| {
            let (rect, _) =
                ui.allocate_exact_size(viewport.size(), egui::Sense::CLICK | egui::Sense::DRAG);
            ui.painter()
                .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(120));
        });

    let frame_pad = f32::from(CARD_INNER_MARGIN) * 2.0 + 2.0;
    let outer_max_w = (viewport.width() - EDGE_MARGIN * 2.0).max(1.0);
    let inner_max_w = (outer_max_w.min(CARD_MAX_WIDTH) - frame_pad).max(1.0);
    let inner_min_w = (CARD_MIN_WIDTH - frame_pad).max(1.0).min(inner_max_w);
    let fg = theme.foreground.as_egui_color();
    let dot_color = theme.ansi(3).as_egui_color();
    let bg_tag_color = theme.ansi(4).as_egui_color();

    let area = egui::Area::new(egui::Id::new("confirm-close-dialog"))
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .order(egui::Order::Tooltip)
        .show(ctx, |ui| {
            let mut action = None;
            let mut rects = ConfirmRects::default();
            egui::Frame::popup(ui.style())
                .fill(theme.background.as_egui_color())
                .stroke(egui::Stroke::new(1.0, theme.tab_border.as_egui_color()))
                .corner_radius(egui::CornerRadius::same(8))
                .inner_margin(egui::Margin::same(CARD_INNER_MARGIN))
                .show(ui, |ui| {
                    ui.set_min_width(inner_min_w);
                    ui.set_max_width(inner_max_w);
                    text_line(
                        ui,
                        egui::RichText::new(confirm.headline())
                            .color(fg)
                            .strong()
                            .size(15.0),
                    );
                    ui.add_space(4.0);
                    text_line(
                        ui,
                        egui::RichText::new(confirm.summary()).color(fg.gamma_multiply(0.8)),
                    );

                    if !confirm.jobs.is_empty() {
                        ui.add_space(10.0);
                        let list_frame = egui::Frame::new()
                            .fill(theme.scrollbar_track.as_egui_color())
                            .stroke(egui::Stroke::new(
                                1.0,
                                theme.tab_border.as_egui_color().gamma_multiply(0.6),
                            ))
                            .corner_radius(egui::CornerRadius::same(5))
                            .inner_margin(egui::Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                let scroll_out = egui::ScrollArea::vertical()
                                    .id_salt("confirm-close-jobs")
                                    .max_height(JOB_LIST_MAX_HEIGHT)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        for (idx, job) in confirm.jobs.iter().enumerate() {
                                            if idx > 0 {
                                                ui.add_space(4.0);
                                            }
                                            let (primary, secondary) = job.display_parts();
                                            ui.horizontal_wrapped(|ui| {
                                                let (dot_rect, _) = ui.allocate_exact_size(
                                                    egui::vec2(8.0, 14.0),
                                                    egui::Sense::hover(),
                                                );
                                                ui.painter().circle_filled(
                                                    dot_rect.center(),
                                                    3.0,
                                                    dot_color,
                                                );
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(primary)
                                                            .color(fg)
                                                            .strong(),
                                                    )
                                                    .selectable(false),
                                                );
                                                if let Some(label) = secondary {
                                                    ui.add(
                                                        egui::Label::new(
                                                            egui::RichText::new(format!(
                                                                "— {label}"
                                                            ))
                                                            .color(fg.gamma_multiply(0.7)),
                                                        )
                                                        .selectable(false),
                                                    );
                                                }
                                                if job.background {
                                                    ui.add(
                                                        egui::Label::new(
                                                            egui::RichText::new("(background)")
                                                                .small()
                                                                .color(bg_tag_color),
                                                        )
                                                        .selectable(false),
                                                    );
                                                }
                                            });
                                        }
                                    });
                                scroll_out.content_size.y > scroll_out.inner_rect.height() + 1.0
                            });
                        rects.job_list = Some(list_frame.response.rect);
                        rects.list_scrollable = list_frame.inner;
                    }

                    ui.add_space(14.0);
                    let show_buttons =
                        |ui: &mut egui::Ui,
                         rects: &mut ConfirmRects,
                         action: &mut Option<ConfirmAction>| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let (confirm_clicked, confirm_rect) = modal_button(
                                        ui,
                                        ConfirmTarget::Confirm,
                                        confirm.confirm_label(),
                                        true,
                                        theme,
                                    );
                                    rects.confirm = Some(confirm_rect);
                                    if confirm_clicked {
                                        *action = Some(ConfirmAction::Confirm);
                                    }
                                    ui.add_space(4.0);
                                    let (cancel_clicked, cancel_rect) = modal_button(
                                        ui,
                                        ConfirmTarget::Cancel,
                                        "Cancel",
                                        false,
                                        theme,
                                    );
                                    rects.cancel = Some(cancel_rect);
                                    if cancel_clicked {
                                        *action = Some(ConfirmAction::Cancel);
                                    }
                                },
                            );
                        };
                    let hint = egui::Label::new(
                        egui::RichText::new("Enter to confirm · Esc to cancel")
                            .small()
                            .color(fg.gamma_multiply(0.55)),
                    )
                    .selectable(false);
                    if ui.available_width() >= 340.0 {
                        ui.horizontal(|ui| {
                            ui.add(hint);
                            show_buttons(ui, &mut rects, &mut action);
                        });
                    } else {
                        ui.add(hint);
                        ui.add_space(6.0);
                        show_buttons(ui, &mut rects, &mut action);
                    }
                });
            (action, rects)
        });
    let (action, mut rects) = area.inner;
    rects.body = Some(area.response.rect);
    (action, rects)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::confirm::{PendingClose, RunningJob};

    const SCREEN: egui::Vec2 = egui::vec2(800.0, 600.0);

    fn input(events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
            events,
            ..Default::default()
        }
    }

    fn pass(
        ctx: &egui::Context,
        confirm: &ConfirmClose,
        events: Vec<egui::Event>,
    ) -> (Option<ConfirmAction>, ConfirmRects) {
        let mut out = (None, ConfirmRects::default());
        let output = ctx.run_ui(input(events), |ui| {
            out = show_confirm_close(ui.ctx(), confirm, Theme::default());
        });
        output.drop_without_applying_deltas();
        out
    }

    fn click(pos: egui::Pos2) -> Vec<Vec<egui::Event>> {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![
            vec![egui::Event::PointerMoved(pos)],
            vec![button(true)],
            vec![button(false)],
        ]
    }

    fn sample_confirm() -> ConfirmClose {
        ConfirmClose {
            action: PendingClose::Quit,
            jobs: vec![
                RunningJob {
                    tab_id: 1,
                    pane_id: 1,
                    command: Some("ssh".into()),
                    label: "ssh | ~/ops".into(),
                    background: false,
                },
                RunningJob {
                    tab_id: 2,
                    pane_id: 2,
                    command: Some("cargo".into()),
                    label: "cargo | ~/dev/cometty".into(),
                    background: true,
                },
            ],
            tab_count: 3,
        }
    }

    fn painted_texts(confirm: &ConfirmClose) -> Vec<String> {
        fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        pass(&ctx, confirm, Vec::new());
        let output = ctx.run_ui(input(Vec::new()), |ui| {
            show_confirm_close(ui.ctx(), confirm, Theme::default());
        });
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut texts);
        }
        output.drop_without_applying_deltas();
        texts
    }

    #[test]
    fn modal_centers_paints_jobs_and_buttons_and_takes_no_focus() {
        let confirm = sample_confirm();
        let texts = painted_texts(&confirm);
        assert!(texts.iter().any(|t| t == "Quit Cometty?"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "ssh"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "cargo"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "(background)"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "Cancel"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "Quit"), "{texts:?}");

        let ctx = egui::Context::default();
        pass(&ctx, &confirm, Vec::new());
        let (_, rects) = pass(&ctx, &confirm, Vec::new());
        let body = rects.body.expect("body rect");
        let cancel = rects.cancel.expect("cancel rect");
        let confirm_btn = rects.confirm.expect("confirm rect");
        assert!(body.contains_rect(cancel) && body.contains_rect(confirm_btn));
        assert!(
            cancel.right() < confirm_btn.left(),
            "macOS button order: Cancel left of Quit"
        );
        assert_eq!(rects.target_at(cancel.center()), ConfirmTarget::Cancel);
        assert_eq!(
            rects.target_at(confirm_btn.center()),
            ConfirmTarget::Confirm
        );
        assert_eq!(
            rects.target_at(egui::pos2(4.0, 4.0)),
            ConfirmTarget::Backdrop
        );

        // Clicking Cancel returns Cancel and leaves egui focus unset.
        let actions: Vec<_> = click(cancel.center())
            .into_iter()
            .filter_map(|ev| pass(&ctx, &confirm, ev).0)
            .collect();
        assert_eq!(actions, vec![ConfirmAction::Cancel]);
        assert_eq!(ctx.memory(|m| m.focused()), None);

        // Clicking Confirm returns Confirm and leaves egui focus unset.
        let actions: Vec<_> = click(confirm_btn.center())
            .into_iter()
            .filter_map(|ev| pass(&ctx, &confirm, ev).0)
            .collect();
        assert_eq!(actions, vec![ConfirmAction::Confirm]);
        assert_eq!(ctx.memory(|m| m.focused()), None);
        assert!(!ctx.egui_wants_keyboard_input());
    }

    #[test]
    fn clicking_backdrop_triggers_no_action_and_absorbs_click_from_widgets_underneath() {
        let confirm = sample_confirm();
        let ctx = egui::Context::default();
        let mut underneath_clicked = false;
        let run = |events: Vec<egui::Event>, underneath_clicked: &mut bool| {
            let mut action = None;
            let output = ctx.run_ui(input(events), |ui| {
                egui::Area::new(egui::Id::new("underneath"))
                    .fixed_pos(egui::pos2(8.0, 8.0))
                    .order(egui::Order::Middle)
                    .show(ui.ctx(), |ui| {
                        if ui.button("Behind modal").clicked() {
                            *underneath_clicked = true;
                        }
                    });
                action = show_confirm_close(ui.ctx(), &confirm, Theme::default()).0;
            });
            output.drop_without_applying_deltas();
            action
        };
        run(Vec::new(), &mut underneath_clicked);
        run(Vec::new(), &mut underneath_clicked);
        let actions: Vec<_> = click(egui::pos2(24.0, 18.0))
            .into_iter()
            .filter_map(|ev| run(ev, &mut underneath_clicked))
            .collect();
        assert!(
            actions.is_empty(),
            "backdrop click neither confirms nor cancels"
        );
        assert!(
            !underneath_clicked,
            "backdrop absorbs clicks over underlying panels"
        );
    }

    #[test]
    fn narrow_viewport_and_long_job_list_stay_bounded_and_scrollable() {
        let confirm = ConfirmClose {
            action: PendingClose::CloseWindow,
            jobs: (0..20)
                .map(|i| RunningJob {
                    tab_id: i,
                    pane_id: i,
                    command: Some(format!("job{i}")),
                    label: format!("job{i} | ~/project-{i}"),
                    background: i % 2 == 0,
                })
                .collect(),
            tab_count: 20,
        };
        let ctx = egui::Context::default();
        let narrow = egui::vec2(300.0, 420.0);
        let run = || {
            let mut rects = ConfirmRects::default();
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, narrow)),
                    ..Default::default()
                },
                |ui| {
                    rects = show_confirm_close(ui.ctx(), &confirm, Theme::default()).1;
                },
            );
            output.drop_without_applying_deltas();
            rects
        };
        run();
        let rects = run();
        let body = rects.body.expect("body rect");
        let cancel = rects.cancel.expect("cancel rect");
        let confirm_btn = rects.confirm.expect("confirm rect");
        assert!(
            body.width() <= narrow.x,
            "card fits narrow viewport: {body:?}"
        );
        assert!(body.contains_rect(cancel) && body.contains_rect(confirm_btn));
        assert!(cancel.right() < confirm_btn.left());
        assert!(rects.list_scrollable, "20 jobs exceed JOB_LIST_MAX_HEIGHT");
        let list = rects.job_list.expect("job list rect");
        assert_eq!(rects.target_at(list.center()), ConfirmTarget::JobList);
    }
}
