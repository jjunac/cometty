//! egui overlay: tab strip + scrollbar chrome (terminal cells stay glyphon).

use super::confirm_ui::{self, ConfirmAction, ConfirmRects};
use super::search_ui::{self, SearchUiOutput};
use super::tabbar_ui::{TabbarOutput, TabbarView};
use super::update_ui::{self, NoticeRects, UpdateAction};
use super::{PaneScroll, PaneView, Renderer, ScrollCtx};

pub(crate) struct OverlayOutput {
    pub(crate) scroll_to: Option<(u64, usize)>,
    pub(crate) selected_tab: Option<u64>,
    pub(crate) close_tab: Option<u64>,
    pub(crate) park_tab: Option<u64>,
    pub(crate) new_tab: bool,
    pub(crate) reordered_tab: Option<crate::tabbar::TabMove>,
    pub(crate) toggle_bg_popover: bool,
    pub(crate) peek_tab: Option<u64>,
    pub(crate) unpark_tab: Option<u64>,
    pub(crate) tab_context_action: Option<crate::tabbar::TabContextAction>,
    pub(crate) search: SearchUiOutput,
    /// Updater action clicked this frame (notice or Settings → Updates),
    /// applied by the app.
    pub(crate) update_action: Option<UpdateAction>,
    /// Close-confirmation modal button clicked this frame, applied by the app.
    pub(crate) confirm_action: Option<ConfirmAction>,
    pub(crate) paint_jobs: Vec<egui::ClippedPrimitive>,
    pub(crate) screen_descriptor: egui_wgpu::ScreenDescriptor,
    /// Consumed by the frame boundary: sets before acquisition, frees only
    /// after the normal or upload-only submission (also on skipped frames).
    pub(crate) textures_delta: egui::TexturesDelta,
    /// Earliest delay egui wants the next frame after (animations, hover
    /// fades, smooth scrolling, tooltips); `Duration::MAX` = none pending.
    pub(crate) egui_repaint_delay: std::time::Duration,
}

/// Skip the egui pass when no chrome is visible: hidden tab bar, closed
/// find/settings/log panels, no input or update notice, and every pane's
/// scrollbar hidden (alt screen, or faded out and not being dragged).
/// Pure for headless testing; the caller still drains egui input and
/// advances the scrollbar fades so animations wake the loop.
#[allow(clippy::too_many_arguments)] // Flat flags keep the rule table-testable.
pub(crate) fn should_skip_overlay(
    tab_h: f32,
    search_open: bool,
    settings_open: bool,
    logs_open: bool,
    confirm_open: bool,
    notice_visible: bool,
    scrollbars_idle: bool,
) -> bool {
    tab_h <= 0.0
        && !search_open
        && !settings_open
        && !logs_open
        && !confirm_open
        && !notice_visible
        && scrollbars_idle
}

/// A pane's scrollbar draws nothing and takes no input.
pub(crate) fn scrollbar_idle(is_alt: bool, opacity: f32, dragging: bool) -> bool {
    is_alt || (opacity <= 0.01 && !dragging)
}

/// Logical screen dimensions and tab-bar height shared across one overlay pass.
#[derive(Clone, Copy)]
struct OverlayMetrics {
    scale: f32,
    screen_w_pts: f32,
    screen_h_pts: f32,
    tab_h: f32,
}

/// Computed scrollbar track geometry for pointer interaction handling.
#[derive(Clone, Copy)]
struct ScrollbarTrack {
    top: f32,
    height: f32,
    thumb_y: f32,
    thumb_h: f32,
    total: usize,
    visible: usize,
}

pub(super) fn overlay_context() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.options_mut(|options| {
        // The overlay consumes one-shot actions and updates app state during paint.
        options.max_passes = std::num::NonZeroUsize::MIN;
        // Zoom shortcuts scale the terminal, not the chrome.
        options.zoom_with_keyboard = false;
    });
    ctx
}

pub(super) fn run_overlay_pass(
    ctx: &egui::Context,
    input: egui::RawInput,
    mut paint: impl FnMut(&egui::Context),
) -> egui::FullOutput {
    // run_ui invokes the widget plugins' pass hooks, including label drag cleanup.
    ctx.run_ui(input, |ui| paint(ui.ctx()))
}

fn scrollbar_area(pane_id: u64, track: egui::Rect) -> egui::Area {
    egui::Area::new(egui::Id::new(("scrollbar", pane_id)))
        .fixed_pos(track.min)
        .default_size(track.size())
        .constrain(false)
        .sense(egui::Sense::hover())
        .order(egui::Order::Foreground)
}

/// Passive backpressure notice at the bottom center of the window.
fn paint_input_notice(ctx: &egui::Context, notice: &str, screen_w_pts: f32) {
    // Passive status, not a focusable control: terminal-owned Tab
    // and IME keep their normal route while input is backpressured.
    egui::Area::new(egui::Id::new("input-notice"))
        .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -12.0))
        .interactable(false)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width((screen_w_pts - 24.0).clamp(1.0, 520.0));
                ui.label(egui::RichText::new(notice).color(egui::Color32::YELLOW));
            });
        });
}

/// Translate scrollbar pointer drags and track clicks into a target scroll offset.
fn handle_scrollbar_interaction(
    resp: &egui::Response,
    scrollbar: &mut crate::scrollbar::ScrollbarUi,
    track: ScrollbarTrack,
    cfg: &crate::config::ScrollbarConfig,
) -> Option<usize> {
    let mut target = None;
    if resp.drag_started() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let y = pos.y - track.top;
            if y >= track.thumb_y && y <= track.thumb_y + track.thumb_h {
                scrollbar.begin_drag(y - track.thumb_y);
            } else {
                target = Some(crate::scrollbar::offset_for_thumb_y(
                    y - track.thumb_h * 0.5,
                    track.height,
                    track.total,
                    track.visible,
                    cfg,
                ));
                scrollbar.begin_drag(track.thumb_h * 0.5);
            }
        }
    } else if resp.dragged()
        && let (Some(pos), Some(grab)) = (resp.interact_pointer_pos(), scrollbar.drag_grab())
    {
        let y = pos.y - track.top - grab;
        target = Some(crate::scrollbar::offset_for_thumb_y(
            y,
            track.height,
            track.total,
            track.visible,
            cfg,
        ));
    }
    if resp.drag_stopped() {
        scrollbar.end_drag();
    } else if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let y = pos.y - track.top;
        if y < track.thumb_y || y > track.thumb_y + track.thumb_h {
            target = Some(crate::scrollbar::offset_for_thumb_y(
                y - track.thumb_h * 0.5,
                track.height,
                track.total,
                track.visible,
                cfg,
            ));
        }
    }
    target
}

impl Renderer {
    pub(crate) fn paint_overlay(
        &mut self,
        panes: &mut [PaneView<'_>],
        mut scroll: ScrollCtx<'_>,
    ) -> OverlayOutput {
        let scale = self.scale_factor.max(1.0);
        // Hidden for a single tab (and no parked tabs): the grid gets the
        // full window height.
        let metrics = OverlayMetrics {
            scale,
            screen_w_pts: self.width as f32 / scale,
            screen_h_pts: self.height as f32 / scale,
            tab_h: crate::app::tab::bar_height_points(scroll.total_tabs, &self.user_config.tabbar),
        };
        let scrollbars_idle = panes.iter().all(|pane| {
            scrollbar_idle(
                pane.scroll.is_alt,
                pane.scroll.ui.opacity,
                pane.scroll.ui.is_dragging(),
            )
        });

        // No chrome visible: skip the egui pass entirely (tessellation +
        // buffer uploads on every blink/output frame). Scrollbar fade still
        // advances via `update` below so it can wake the loop while animating.
        if should_skip_overlay(
            metrics.tab_h,
            scroll.search.open,
            scroll.settings.open,
            scroll.logs.open,
            scroll.confirm_close.is_some(),
            scroll.input_notice.is_some()
                || scroll.update_notice.is_some()
                || scroll.whatsnew.is_some()
                || scroll.prompt_hover.is_some()
                || scroll.pane_zoomed,
            scrollbars_idle,
        ) {
            return self.skip_overlay_pass(scroll.window, panes, scroll.tab_drag, metrics.scale);
        }

        let egui_input = self.egui_state.take_egui_input(scroll.window);
        let ctx = self.egui_ctx.clone();
        crate::perf::add(crate::perf::Metric::EguiPass, 1);
        let (
            mut tab_actions,
            mut scroll_to,
            mut search_actions,
            mut update_action,
            mut confirm_action,
        ) = (
            TabbarOutput::default(),
            None,
            SearchUiOutput::default(),
            None,
            None,
        );
        let mut full_output = run_overlay_pass(&ctx, egui_input, |ctx| {
            if let Some((hover, pane_rect)) = scroll.prompt_hover {
                self.paint_prompt_hover_tooltip(ctx, hover, pane_rect, metrics);
            }
            if let Some(notice) = scroll.input_notice {
                paint_input_notice(ctx, notice, metrics.screen_w_pts);
            }
            tab_actions = self.paint_top_bar_and_menus(ctx, &mut scroll, metrics);
            let scrollbar_delay;
            (scroll_to, scrollbar_delay) = self.paint_pane_scrollbars(ctx, panes, metrics.scale);
            // A zoomed split hides its other panes: say so, top-left of the pane.
            if scroll.pane_zoomed
                && let Some(pane) = panes.first()
            {
                self.paint_zoom_badge(ctx, pane.rect, metrics.scale);
            }
            (search_actions, update_action) = self.paint_floating_chrome(ctx, &mut scroll, metrics);
            if scrollbar_delay != std::time::Duration::MAX {
                ctx.request_repaint_after(scrollbar_delay);
            }
            confirm_action = self.paint_panels_and_modals(ctx, &mut scroll, &mut update_action);
        });
        // Earliest frame egui wants next: animations, hover fades, smooth
        // scrolling and tooltip delays all land here. `MAX` = nothing
        // pending; the app schedules its event-loop wake off this.
        let egui_repaint_delay = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(std::time::Duration::MAX, |out| out.repaint_delay);
        self.egui_state
            .handle_platform_output(scroll.window, full_output.platform_output);
        // egui enables IME only for its own text fields (disabling it
        // otherwise), which would make macOS dead keys vanish. Re-assert it
        // after egui's decision whenever no text field or modal owns the
        // keyboard; commits flow to the PTY via `App::on_ime`.
        self.ensure_terminal_ime(
            scroll.window,
            scroll.settings.open || scroll.confirm_close.is_some(),
        );
        let paint_jobs = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);

        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.width, self.height],
            pixels_per_point: metrics.scale,
        };
        OverlayOutput {
            scroll_to,
            selected_tab: tab_actions.selected_tab,
            close_tab: tab_actions.close_tab,
            park_tab: tab_actions.park_tab,
            new_tab: tab_actions.new_tab,
            reordered_tab: tab_actions.reordered_tab,
            toggle_bg_popover: tab_actions.toggle_popover,
            peek_tab: tab_actions.peek_tab,
            unpark_tab: tab_actions.unpark_tab,
            tab_context_action: tab_actions.context_action,
            search: search_actions,
            update_action,
            confirm_action,
            paint_jobs,
            screen_descriptor,
            textures_delta: std::mem::take(&mut full_output.textures_delta),
            egui_repaint_delay,
        }
    }

    /// Early-return fast path when no chrome is visible: drain pending egui
    /// input, clear cached hit rects, drop stale egui focus/IME ownership, and
    /// advance scrollbar fade timers without running a full egui pass.
    fn skip_overlay_pass(
        &mut self,
        window: &winit::window::Window,
        panes: &mut [PaneView<'_>],
        tab_drag: &mut crate::tabbar::TabDrag,
        scale: f32,
    ) -> OverlayOutput {
        let _ = self.egui_state.take_egui_input(window);
        self.search_bar_rect = None;
        self.update_notice_rects = NoticeRects::default();
        self.confirm_close_rects = ConfirmRects::default();
        self.tabbar_ui.clear();
        tab_drag.retain_source(false);
        tab_drag.finish_frame();
        // No chrome is visible, so any egui focus left over from a panel
        // or find bar that just closed is stale. This early return skips
        // the full pass that would run egui's dead-man's-switch, so drop
        // it here or the terminal would keep losing keys and IME.
        self.surrender_egui_focus();
        // No panels or text fields can be focused now: keep window
        // IME on so dead keys reach `App::on_ime` (egui leaves it off).
        self.ensure_terminal_ime(window, false);
        let now = std::time::Instant::now();
        let scrollbar_cfg = &self.user_config.scrollbar;
        let egui_repaint_delay = panes
            .iter_mut()
            .map(|pane| {
                let s = &mut pane.scroll;
                s.ui.update(
                    now,
                    s.total,
                    s.visible,
                    s.offset,
                    s.is_alt,
                    false,
                    scrollbar_cfg,
                )
            })
            .min()
            .unwrap_or(std::time::Duration::MAX);
        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.width, self.height],
            pixels_per_point: scale,
        };
        OverlayOutput {
            scroll_to: None,
            selected_tab: None,
            close_tab: None,
            park_tab: None,
            new_tab: false,
            reordered_tab: None,
            toggle_bg_popover: false,
            peek_tab: None,
            unpark_tab: None,
            tab_context_action: None,
            search: SearchUiOutput::default(),
            update_action: None,
            confirm_action: None,
            paint_jobs: Vec::new(),
            screen_descriptor,
            textures_delta: egui::TexturesDelta::default(),
            egui_repaint_delay,
        }
    }

    fn paint_prompt_hover_tooltip(
        &self,
        ctx: &egui::Context,
        hover: crate::prompt::PromptGutterHover,
        pane_rect: crate::panes::Rect,
        metrics: OverlayMetrics,
    ) {
        let theme = self.theme;
        let scale = metrics.scale;
        let tab_h = metrics.tab_h;
        let max_x = (metrics.screen_w_pts - 24.0).max(0.0);
        let max_y = (metrics.screen_h_pts - 28.0).max(tab_h);
        let gutter_pts = self.prompt_gutter_px() / scale;
        let row_h_pts = (self.line_height / scale).max(1.0);
        let (pane_x, pane_y) = (pane_rect.x as f32 / scale, pane_rect.y as f32 / scale);
        let x = (pane_x + gutter_pts + 6.0).min(max_x);
        let y = (pane_y + hover.view_row as f32 * row_h_pts).clamp(tab_h, max_y);
        let dot_color = match hover.status {
            crate::prompt::CommandStatus::Finished(Some(0)) => theme.palette[2],
            crate::prompt::CommandStatus::Finished(Some(_)) => theme.palette[1],
            crate::prompt::CommandStatus::Running => theme.palette[4],
            _ => theme.tab_border,
        }
        .as_egui_color();
        egui::Area::new(egui::Id::new("prompt-gutter-tooltip"))
            .fixed_pos(egui::pos2(x, y))
            .interactable(false)
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(8.0, 12.0), egui::Sense::hover());
                        ui.painter().circle_filled(rect.center(), 3.0, dot_color);
                        ui.label(
                            egui::RichText::new(hover.tooltip_text())
                                .small()
                                .color(theme.foreground.as_egui_color()),
                        );
                    });
                });
            });
    }

    fn paint_top_bar_and_menus(
        &mut self,
        ctx: &egui::Context,
        scroll: &mut ScrollCtx<'_>,
        metrics: OverlayMetrics,
    ) -> TabbarOutput {
        self.tabbar_ui.show(
            ctx,
            TabbarView {
                width: metrics.screen_w_pts,
                height: metrics.tab_h,
                screen_height: metrics.screen_h_pts,
                tabs: scroll.tabs,
                active: scroll.active_tab,
                background: scroll.background_tabs,
                peeking: scroll.peeking,
                popover_open: scroll.bg_popover_open,
                context_menu: scroll.tab_menu.take(),
                hover_card: scroll.tab_hover_card.take(),
                now: std::time::Instant::now(),
            },
            scroll.tab_drag,
            &self.user_config.tabbar,
            self.theme,
        )
    }

    /// Paint one overlay scrollbar per pane, inside the pane's own rectangle.
    /// Each fades and drags independently; the earliest repaint any of them
    /// wants joins the frame's delay.
    fn paint_pane_scrollbars(
        &self,
        ctx: &egui::Context,
        panes: &mut [PaneView<'_>],
        scale: f32,
    ) -> (Option<(u64, usize)>, std::time::Duration) {
        let mut scroll_to = None;
        let mut scrollbar_delay = std::time::Duration::MAX;
        for pane in panes.iter_mut() {
            let (pane_scroll, delay) = Self::paint_pane_scrollbar(
                ctx,
                pane.id,
                pane.rect,
                &mut pane.scroll,
                scale,
                &self.user_config.scrollbar,
                self.theme,
            );
            if let Some(target) = pane_scroll {
                scroll_to = Some((pane.id, target));
            }
            scrollbar_delay = scrollbar_delay.min(delay);
        }
        (scroll_to, scrollbar_delay)
    }

    fn paint_pane_scrollbar(
        ctx: &egui::Context,
        pane_id: u64,
        rect: crate::panes::Rect,
        scroll: &mut PaneScroll<'_>,
        scale: f32,
        cfg: &crate::config::ScrollbarConfig,
        theme: crate::theme::Theme,
    ) -> (Option<usize>, std::time::Duration) {
        let (total, visible, offset, is_alt) =
            (scroll.total, scroll.visible, scroll.offset, scroll.is_alt);
        let scrollbar = &mut *scroll.ui;
        let opacity = scrollbar.opacity;
        let mut hovered = false;
        let mut scroll_to = None;
        let track_h = rect.h as f32 / scale;
        if scrollbar.interactive(is_alt)
            && let Some((thumb_y, thumb_h)) =
                crate::scrollbar::geometry(track_h, total, visible, offset, cfg)
        {
            let track = egui::Rect::from_min_size(
                egui::pos2(
                    rect.right() as f32 / scale - cfg.track_width - cfg.pad,
                    rect.y as f32 / scale,
                ),
                egui::vec2(cfg.track_width, track_h),
            );
            scrollbar_area(pane_id, track).show(ctx, |ui| {
                let (track_rect, resp) =
                    ui.allocate_exact_size(track.size(), egui::Sense::CLICK | egui::Sense::DRAG);
                let thumb_rect = egui::Rect::from_min_size(
                    track_rect.min + egui::vec2(0.0, thumb_y),
                    egui::vec2(track_rect.width(), thumb_h),
                );
                let painter = ui.painter().clone();
                let track_col = theme
                    .scrollbar_track
                    .as_egui_color()
                    .gamma_multiply((opacity * 0.45).clamp(0.0, 1.0));
                painter.rect_filled(track_rect, egui::CornerRadius::same(4), track_col);

                hovered = resp.hovered() || resp.dragged();
                let active = scrollbar.is_dragging() || resp.dragged() || resp.hovered();
                let thumb_base = if active {
                    theme.scrollbar_hover.as_egui_color()
                } else {
                    theme.scrollbar_thumb.as_egui_color()
                };
                painter.rect_filled(
                    thumb_rect,
                    egui::CornerRadius::same(4),
                    thumb_base.gamma_multiply(opacity.clamp(0.0, 1.0)),
                );

                scroll_to = handle_scrollbar_interaction(
                    &resp,
                    scrollbar,
                    ScrollbarTrack {
                        top: track_rect.top(),
                        height: track_h,
                        thumb_y,
                        thumb_h,
                        total,
                        visible,
                    },
                    cfg,
                );
            });
        }
        // Scrollbar fade/drag advances inside the pass, so its repaint
        // request (while still animating) is part of the frame's
        // `repaint_delay` below instead of being dropped after `end_pass`.
        let now = std::time::Instant::now();
        let delay = scrollbar.update(now, total, visible, offset, is_alt, hovered, cfg);
        (scroll_to, delay)
    }

    fn paint_zoom_badge(&self, ctx: &egui::Context, pane_rect: crate::panes::Rect, scale: f32) {
        let (x, y) = (
            pane_rect.x as f32 / scale + 8.0,
            pane_rect.y as f32 / scale + 6.0,
        );
        let theme = self.theme;
        egui::Area::new(egui::Id::new("pane-zoom-badge"))
            .fixed_pos(egui::pos2(x, y))
            .interactable(false)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.label(
                        egui::RichText::new("Zoomed")
                            .small()
                            .color(theme.foreground.as_egui_color()),
                    );
                });
            });
    }

    /// Floating find bar and bottom-right update notice, drawn before the
    /// panels so panel windows stack above them where they overlap.
    fn paint_floating_chrome(
        &mut self,
        ctx: &egui::Context,
        scroll: &mut ScrollCtx<'_>,
        metrics: OverlayMetrics,
    ) -> (SearchUiOutput, Option<UpdateAction>) {
        // Find bar (floating overlay; Cmd+F on macOS, Ctrl+F elsewhere).
        // Drawn before the panels so their windows stack above it where
        // they overlap.
        let search_actions = search_ui::show_search(ctx, scroll.search, metrics.tab_h);
        self.search_bar_rect = search_actions.rect;
        // Update notice: passive chrome in the bottom-right corner, clear of
        // the scrollbar track. Its buttons use the non-focusable click
        // sense, so terminal-owned Tab and IME keep their route. Rects are
        // kept for pointer routing; the action is applied after the frame.
        let (update_action, notice_rects) = match scroll.update_notice {
            Some(notice) => update_ui::show_update_notice(
                ctx,
                notice,
                self.theme,
                metrics.screen_w_pts,
                &self.user_config.scrollbar,
            ),
            None => (None, NoticeRects::default()),
        };
        self.update_notice_rects = notice_rects;
        (search_actions, update_action)
    }

    /// Sidebar/floating panels (Settings, Logs, What's new) and the
    /// close-confirmation modal painted last at `Order::Tooltip`.
    fn paint_panels_and_modals(
        &mut self,
        ctx: &egui::Context,
        scroll: &mut ScrollCtx<'_>,
        update_action: &mut Option<UpdateAction>,
    ) -> Option<ConfirmAction> {
        // Settings overlay (sidebar window when open; the entry point
        // lives in the native OS menu bar). Edits mutate `config` in
        // place; the app diffs + saves after the frame via
        // `apply_settings_changes`.
        let settings_actions =
            super::settings_ui::show_settings(ctx, scroll.settings, scroll.config);
        if settings_actions.check_updates && update_action.is_none() {
            *update_action = Some(UpdateAction::CheckNow);
        }
        // Log viewer (floating window when open; toggled from the menu
        // bar or Ctrl/Cmd+Shift+L). Reads the app-wide ring buffer.
        super::log_ui::show_logs(ctx, scroll.logs, scroll.log_buffer);
        // "What's new" after an upgrade (or from the Help menu): a
        // centered window above the panels, below the confirm modal.
        if let Some(window) = scroll.whatsnew.as_deref_mut() {
            super::whatsnew_ui::show_whatsnew(ctx, window, self.theme);
        }
        // Close confirmation modal: painted last at `Order::Tooltip` so its
        // backdrop + dialog stack above Settings, Logs, and every other overlay.
        let (action, confirm_rects) = match scroll.confirm_close {
            Some(confirm) => confirm_ui::show_confirm_close(ctx, confirm, self.theme),
            None => (None, ConfirmRects::default()),
        };
        self.confirm_close_rects = confirm_rects;
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolled_split_panes_leave_the_tab_strip_clickable() {
        use crate::config::Config;
        use crate::scrollbar::ScrollbarUi;
        use crate::tabbar::{StripTarget, TabDrag, TabLabel};
        use egui::{Event, PointerButton, pos2};

        let ctx = overlay_context();
        let config = Config::default();
        let theme = crate::theme::Theme::default();
        let tabs = [1, 2].map(|id| TabLabel {
            id,
            title: format!("Tab {id}"),
            ..Default::default()
        });
        let mut strip = super::super::tabbar_ui::TabbarUi::default();
        let mut drag = TabDrag::default();
        let mut scrollbars =
            std::array::from_fn::<_, 2, _>(|_| ScrollbarUi::new(std::time::Instant::now()));
        let mut frame = |events| {
            let mut selected = None;
            let mut tab_pos = None;
            let mut scroll_to = [None, None];
            run_overlay_pass(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 600.0))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    selected = strip
                        .show(
                            ctx,
                            TabbarView {
                                width: 800.0,
                                height: config.tabbar.height,
                                screen_height: 600.0,
                                tabs: &tabs,
                                active: Some(0),
                                background: &[],
                                peeking: None,
                                popover_open: false,
                                context_menu: None,
                                hover_card: None,
                                now: std::time::Instant::now(),
                            },
                            &mut drag,
                            &config.tabbar,
                            theme,
                        )
                        .selected_tab;
                    let y = config.tabbar.height * 0.5;
                    tab_pos = (0..800)
                        .map(|x| pos2(x as f32, y))
                        .filter(|pos| strip.target_at(pos.x, pos.y) == StripTarget::Tab(2))
                        .nth(12);
                    for (i, scrollbar) in scrollbars.iter_mut().enumerate() {
                        scroll_to[i] = Renderer::paint_pane_scrollbar(
                            ctx,
                            3 + i as u64,
                            crate::panes::Rect {
                                x: 400 * i as u32,
                                y: config.tabbar.height as u32,
                                w: 400,
                                h: 600 - config.tabbar.height as u32,
                            },
                            &mut PaneScroll {
                                ui: scrollbar,
                                total: 200,
                                visible: 30,
                                offset: 80,
                                is_alt: false,
                            },
                            1.0,
                            &config.scrollbar,
                            theme,
                        )
                        .0;
                    }
                },
            )
            .drop_without_applying_deltas();
            (selected, tab_pos, scroll_to)
        };
        let button = |pressed, pos| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };

        frame(vec![]);
        frame(vec![]);
        let tab = frame(vec![]).1.unwrap();
        frame(vec![Event::PointerMoved(tab)]);
        frame(vec![button(true, tab)]);
        let (selected, _, targets) = frame(vec![button(false, tab)]);
        assert_eq!(selected, Some(2));
        assert_eq!(targets, [None, None]);

        let track = pos2(
            400.0 - config.scrollbar.pad - config.scrollbar.track_width * 0.5,
            80.0,
        );
        frame(vec![Event::PointerMoved(track)]);
        frame(vec![button(true, track)]);
        let (selected, _, targets) = frame(vec![button(false, track)]);
        assert_eq!(selected, None);
        assert!(targets[0].is_some_and(|offset| offset > 80));
        assert_eq!(targets[1], None);

        let height = 600.0 - config.tabbar.height;
        let (thumb_y, thumb_height) =
            crate::scrollbar::geometry(height, 200, 30, 80, &config.scrollbar).unwrap();
        let thumb = pos2(track.x, config.tabbar.height + thumb_y + thumb_height * 0.5);
        frame(vec![Event::PointerMoved(thumb)]);
        frame(vec![button(true, thumb)]);
        frame(vec![Event::PointerMoved(thumb + egui::vec2(0.0, 10.0))]);
        let end = thumb + egui::vec2(0.0, 35.0);
        let (_, _, targets) = frame(vec![Event::PointerMoved(end)]);
        assert!(targets[0].is_some_and(|offset| offset < 80));
        assert_eq!(targets[1], None);
        frame(vec![button(false, end)]);
        assert!(!scrollbars[0].is_dragging());
    }

    #[test]
    fn scrollbar_is_idle_when_alt_or_faded_and_not_dragged() {
        assert!(scrollbar_idle(true, 1.0, true));
        assert!(scrollbar_idle(false, 0.0, false));
        assert!(!scrollbar_idle(false, 1.0, false));
        assert!(!scrollbar_idle(false, 0.0, true));
    }

    #[test]
    fn overlay_skips_only_when_no_chrome_visible() {
        // Idle single-tab, panels closed, no confirm/notice, scrollbars idle: skip.
        assert!(should_skip_overlay(
            0.0, false, false, false, false, false, true
        ));
        // Any visible chrome keeps the pass.
        assert!(!should_skip_overlay(
            38.0, false, false, false, false, false, true
        ));
        assert!(!should_skip_overlay(
            0.0, true, false, false, false, false, true
        ));
        assert!(!should_skip_overlay(
            0.0, false, true, false, false, false, true
        ));
        assert!(!should_skip_overlay(
            0.0, false, false, true, false, false, true
        ));
        assert!(!should_skip_overlay(
            0.0, false, false, false, true, false, true
        ));
        // A visible or dragged scrollbar in any pane keeps the pass.
        assert!(!should_skip_overlay(
            0.0, false, false, false, false, false, false
        ));
        // An input or update notice keeps the pass, even with idle scrollbars.
        assert!(!should_skip_overlay(
            0.0, false, false, false, false, true, true
        ));
    }
}
