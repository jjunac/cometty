//! Settings panel widgets (egui overlay).
//!
//! Drawn inside the overlay's single egui pass: the entry point lives in
//! the native OS menu bar (`Cometty > Settings`, plus `Ctrl+,` / `Cmd+,`),
//! so this module only draws the sidebar + detail window when open. All
//! edits mutate [`Config`] in place and report back through `changed`; the
//! app live-applies the diff and auto-saves afterwards.

use super::theme_preview;
use crate::app::settings::{
    ATTENTION_MODES, CURSOR_SHAPES, CheckButtonState, FONT_FAMILIES, LINK_MODIFIERS,
    LINK_UNDERLINES, LOG_LEVELS, OSC52_MODES, SESSION_RESTORE_MODES, SettingsPanel,
    SettingsSection, UpdateStatusView, is_known_theme, normalize_min_max, repair_finite_f32,
    repair_min_u32, repair_min_u64, repair_min_usize, repair_positive_f32, repair_positive_f64,
    reset_all, reset_section, sanitize_cursor_shape, sanitize_key_label,
};
use crate::config::{Config, MAX_LOG_BUFFER_LINES, MIN_LOG_BUFFER_LINES};

/// Post-frame actions reported by [`show_settings`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SettingsUiOutput {
    /// A widget mutated `config` during this pass (used by headless tests;
    /// the app diffs `config` against its pre-frame snapshot).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) changed: bool,
    /// The user clicked "Check for updates" in the Updates section.
    pub(crate) check_updates: bool,
}

/// Size limits for the centered Settings dialog (logical points).
const MIN_SIZE: egui::Vec2 = egui::vec2(560.0, 400.0);
const MAX_SIZE: egui::Vec2 = egui::vec2(760.0, 680.0);
const EDGE_PAD: f32 = 8.0;

/// Compute the centered Settings dialog rect inside `area`: targets 80% of
/// the viewport, floors at `MIN_SIZE` so the sidebar and detail columns
/// stay usable, caps at `MAX_SIZE` so large screens don't stretch controls
/// across the viewport, and shrinks to fit `area` minus `EDGE_PAD` on tiny
/// windows.
fn settings_window_rect(area: egui::Rect) -> egui::Rect {
    let fit = egui::vec2(
        (area.width() - EDGE_PAD * 2.0).max(1.0),
        (area.height() - EDGE_PAD * 2.0).max(1.0),
    );
    let size = egui::vec2(area.width() * 0.8, area.height() * 0.8)
        .clamp(MIN_SIZE, MAX_SIZE)
        .min(fit);
    egui::Rect::from_center_size(area.center(), size)
}

/// Paint the settings window when open (nothing when closed — the native
/// menu bar owns the entry point).
pub(crate) fn show_settings(
    ctx: &egui::Context,
    settings: &mut SettingsPanel,
    config: &mut Config,
) -> SettingsUiOutput {
    if !settings.open {
        return SettingsUiOutput::default();
    }

    let mut changed = false;
    let mut check_updates = false;
    // Fixed centered dialog: 80% of the main frame clamped to
    // `MIN_SIZE..=MAX_SIZE` (and viewport fit), never movable/resizable so
    // switching sections can't shift it. `open` binding gives the title bar
    // its `x`; `collapsible(false)` removes the collapse triangle.
    let mut open = true;
    let rect = settings_window_rect(ctx.viewport_rect());
    egui::Window::new("Settings")
        .id(egui::Id::new("settings-window"))
        .fixed_rect(rect)
        .resizable(false)
        .movable(false)
        .collapsible(false)
        .open(&mut open)
        .show(ctx, |ui| {
            // Fill the fixed dialog rect so the window stays at `rect.size()`
            // and centered across sections instead of shrinking vertically to
            // short panes.
            ui.set_min_size(ui.available_size());
            if let Some(banner) = settings.cli_banner() {
                ui.colored_label(egui::Color32::YELLOW, banner);
            }
            if settings.corrupt_at_startup {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    "Config file was unreadable at startup; showing defaults. \
                     Edits will overwrite it on save.",
                );
            }
            egui::Panel::bottom("settings-footer")
                .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                    top: 6,
                    ..Default::default()
                }))
                .show_separator_line(true)
                .show(ui, |ui| {
                    if let Some(notice) = settings.notice.clone() {
                        ui.colored_label(egui::Color32::YELLOW, notice);
                    }
                    if let Some(err) = settings.last_error.clone() {
                        ui.horizontal(|ui| {
                            ui.colored_label(egui::Color32::LIGHT_RED, err);
                            if ui.small_button("Dismiss").clicked() {
                                settings.last_error = None;
                            }
                        });
                    }
                    ui.label(
                        egui::RichText::new(format!("Saving to {}", settings.config_path_label()))
                            .small()
                            .weak(),
                    );
                    ui.horizontal(|ui| {
                        if ui
                            .button("Reset all to defaults")
                            .on_hover_text("Reset every section and auto-save")
                            .clicked()
                        {
                            reset_all(config);
                            settings.notice = Some("All settings reset to defaults".to_string());
                            changed = true;
                        }
                    });
                });
            egui::Panel::left("settings-sidebar")
                .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                    right: 8,
                    bottom: 6,
                    ..Default::default()
                }))
                .resizable(false)
                .exact_size(112.0)
                .show_separator_line(true)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("settings-sidebar-scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for s in SettingsSection::ALL {
                                if ui
                                    .selectable_label(settings.section == s, s.title())
                                    .clicked()
                                {
                                    settings.section = s;
                                    settings.notice = None;
                                }
                            }
                        });
                });
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                    left: 8,
                    bottom: 6,
                    ..Default::default()
                }))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("settings-detail-scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                let section = settings.section;
                                ui.horizontal(|ui| {
                                    ui.heading(section.title());
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .small_button("Reset section")
                                                .on_hover_text(format!(
                                                    "Reset {} to defaults",
                                                    section.title()
                                                ))
                                                .clicked()
                                            {
                                                reset_section(config, section);
                                                settings.notice = Some(format!(
                                                    "{} reset to defaults",
                                                    section.title()
                                                ));
                                                changed = true;
                                            }
                                        },
                                    );
                                });
                                ui.separator();
                                let cli_override = settings.cli_theme_override.is_some();
                                {
                                    let mut ed = Edit {
                                        changed: &mut changed,
                                        notice: &mut settings.notice,
                                    };
                                    check_updates |= show_section(
                                        ui,
                                        section,
                                        cli_override,
                                        config,
                                        settings.history_usage,
                                        &settings.update_status,
                                        &mut ed,
                                    );
                                }
                            });
                        });
                });
        });
    // Title-bar `x` was clicked: mirror it into panel state.
    if !open {
        settings.close();
    }
    SettingsUiOutput {
        changed,
        check_updates,
    }
}

/// Edit accumulator: threads `changed` + inline `notice` through widgets.
struct Edit<'a> {
    changed: &'a mut bool,
    notice: &'a mut Option<String>,
}

/// Fixed-width slot left of every setting label: empty at default,
/// `•` when modified, `⟲` reset button on row hover. Reserving the
/// width up front keeps rows from shifting when the button appears.
const RESET_SLOT_WIDTH: f32 = 18.0;

fn begin_reset_slot(ui: &mut egui::Ui) -> egui::Rect {
    let height = ui.spacing().interact_size.y;
    ui.allocate_exact_size(egui::vec2(RESET_SLOT_WIDTH, height), egui::Sense::hover())
        .0
}

fn end_reset_slot(ui: &mut egui::Ui, slot: egui::Rect, label: &str, modified: bool) -> bool {
    if !modified {
        return false;
    }
    let hovered = ui.rect_contains_pointer(ui.min_rect());
    if hovered {
        ui.put(slot, egui::Button::new("⟲").small())
            .on_hover_text(format!("Reset {label} to default"))
            .clicked()
    } else {
        ui.put(
            slot,
            egui::Label::new(
                egui::RichText::new("•")
                    .small()
                    .color(egui::Color32::YELLOW),
            ),
        )
        .on_hover_text("Modified from default — hover to reset");
        false
    }
}

impl Edit<'_> {
    fn mark(&mut self) {
        *self.changed = true;
    }

    fn note(&mut self, msg: String) {
        *self.notice = Some(msg);
    }

    /// Positive-float row. The `DragValue` rejects non-numeric keystrokes;
    /// out-of-range input snaps back to the compiled default with a hint.
    fn f32(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        value: &mut f32,
        range: std::ops::RangeInclusive<f32>,
        default: f32,
    ) {
        ui.horizontal(|ui| {
            let slot = begin_reset_slot(ui);
            ui.label(label);
            if ui
                .add(egui::DragValue::new(value).range(range).speed(0.1))
                .changed()
            {
                let (fixed, repaired) = repair_positive_f32(*value, default);
                *value = fixed;
                if repaired {
                    self.note(format!("{label} must be positive; reset to {default}"));
                }
                self.mark();
            }
            if end_reset_slot(ui, slot, label, *value != default) {
                *value = default;
                self.mark();
            }
        });
    }

    /// Float row where zero is legal (only non-finite input is repaired).
    fn f32_or_zero(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        value: &mut f32,
        range: std::ops::RangeInclusive<f32>,
        default: f32,
    ) {
        ui.horizontal(|ui| {
            let slot = begin_reset_slot(ui);
            ui.label(label);
            if ui
                .add(egui::DragValue::new(value).range(range).speed(0.1))
                .changed()
            {
                let (fixed, repaired) = repair_finite_f32(*value, default);
                *value = fixed;
                if repaired {
                    self.note(format!("{label} must be a number; reset to {default}"));
                }
                self.mark();
            }
            if end_reset_slot(ui, slot, label, *value != default) {
                *value = default;
                self.mark();
            }
        });
    }

    fn usize(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        value: &mut usize,
        range: std::ops::RangeInclusive<usize>,
        min: usize,
        default: usize,
    ) {
        ui.horizontal(|ui| {
            let slot = begin_reset_slot(ui);
            ui.label(label);
            if ui.add(egui::DragValue::new(value).range(range)).changed() {
                let (fixed, repaired) = repair_min_usize(*value, min, default);
                *value = fixed;
                if repaired {
                    self.note(format!("{label} must be ≥ {min}; reset to {default}"));
                }
                self.mark();
            }
            if end_reset_slot(ui, slot, label, *value != default) {
                *value = default;
                self.mark();
            }
        });
    }

    fn u32(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        value: &mut u32,
        range: std::ops::RangeInclusive<u32>,
        min: u32,
        default: u32,
    ) {
        ui.horizontal(|ui| {
            let slot = begin_reset_slot(ui);
            ui.label(label);
            if ui.add(egui::DragValue::new(value).range(range)).changed() {
                let (fixed, repaired) = repair_min_u32(*value, min, default);
                *value = fixed;
                if repaired {
                    self.note(format!("{label} must be ≥ {min}; reset to {default}"));
                }
                self.mark();
            }
            if end_reset_slot(ui, slot, label, *value != default) {
                *value = default;
                self.mark();
            }
        });
    }

    fn u64(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        value: &mut u64,
        range: std::ops::RangeInclusive<u64>,
        min: u64,
        default: u64,
    ) {
        ui.horizontal(|ui| {
            let slot = begin_reset_slot(ui);
            ui.label(label);
            if ui.add(egui::DragValue::new(value).range(range)).changed() {
                let (fixed, repaired) = repair_min_u64(*value, min, default);
                *value = fixed;
                if repaired {
                    self.note(format!("{label} must be ≥ {min}; reset to {default}"));
                }
                self.mark();
            }
            if end_reset_slot(ui, slot, label, *value != default) {
                *value = default;
                self.mark();
            }
        });
    }

    fn u8(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        value: &mut u8,
        range: std::ops::RangeInclusive<u8>,
        default: u8,
    ) {
        ui.horizontal(|ui| {
            let slot = begin_reset_slot(ui);
            ui.label(label);
            if ui.add(egui::DragValue::new(value).range(range)).changed() {
                self.mark();
            }
            if end_reset_slot(ui, slot, label, *value != default) {
                *value = default;
                self.mark();
            }
        });
    }

    fn f64(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        value: &mut f64,
        range: std::ops::RangeInclusive<f64>,
        default: f64,
    ) {
        ui.horizontal(|ui| {
            let slot = begin_reset_slot(ui);
            ui.label(label);
            if ui
                .add(egui::DragValue::new(value).range(range).speed(0.1))
                .changed()
            {
                let (fixed, repaired) = repair_positive_f64(*value, default);
                *value = fixed;
                if repaired {
                    self.note(format!("{label} must be positive; reset to {default}"));
                }
                self.mark();
            }
            if end_reset_slot(ui, slot, label, *value != default) {
                *value = default;
                self.mark();
            }
        });
    }

    fn flag(&mut self, ui: &mut egui::Ui, label: &str, value: &mut bool, default: bool) {
        ui.horizontal(|ui| {
            let slot = begin_reset_slot(ui);
            if ui.checkbox(value, label).changed() {
                self.mark();
            }
            if end_reset_slot(ui, slot, label, *value != default) {
                *value = default;
                self.mark();
            }
        });
    }

    fn text(&mut self, ui: &mut egui::Ui, label: &str, value: &mut String, default: &str) {
        ui.horizontal(|ui| {
            let slot = begin_reset_slot(ui);
            ui.label(label);
            if ui.text_edit_singleline(value).changed() {
                self.mark();
            }
            if end_reset_slot(ui, slot, label, value.as_str() != default) {
                *value = default.to_string();
                self.mark();
            }
        });
    }
}

/// Returns `true` when the user clicked the manual "Check for updates" button
/// in the Updates section.
fn show_section(
    ui: &mut egui::Ui,
    section: SettingsSection,
    cli_override: bool,
    config: &mut Config,
    history_usage: Option<(usize, usize, u64)>,
    update_status: &UpdateStatusView,
    ed: &mut Edit,
) -> bool {
    let d = Config::default();
    match section {
        SettingsSection::Theme => {
            if cli_override {
                ui.label(
                    "Color theme edits save to the file; the live session keeps \
                    the CLI theme until relaunch without --theme.",
                );
            }
            if !is_known_theme(&config.theme.name) {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    format!(
                        "Unknown theme {:?}; pick one or type a name.",
                        config.theme.name
                    ),
                );
            }
            ui.horizontal(|ui| {
                let slot = begin_reset_slot(ui);
                ui.label("Color theme");
                ui.horizontal_wrapped(|ui| {
                    for theme in crate::theme::Theme::all() {
                        let selected = config.theme.name == theme.name;
                        if theme_preview::theme_button(ui, theme.name, selected) && !selected {
                            config.theme.name = theme.name.to_string();
                            ed.mark();
                        }
                    }
                });
                if end_reset_slot(ui, slot, "theme", config.theme.name != d.theme.name) {
                    config.theme.name = d.theme.name.clone();
                    ed.mark();
                }
            });
            if !is_known_theme(&config.theme.name) {
                ed.text(ui, "Custom name", &mut config.theme.name, &d.theme.name);
                if config.theme.name.trim().is_empty() {
                    config.theme.name = d.theme.name.clone();
                    ed.note("Theme name can't be empty; reset to default".to_string());
                    ed.mark();
                }
            }
            ed.flag(
                ui,
                "Brighten bold ANSI colors",
                &mut config.theme.bold_is_bright,
                d.theme.bold_is_bright,
            );
            ui.label(
                egui::RichText::new(
                    "Draw bold text with standard ANSI foreground colors (0–7) \
                     using their bright counterparts (8–15).",
                )
                .small()
                .weak(),
            );
            ui.add_space(8.0);
            theme_preview::show_theme_preview(ui, &config.theme.name, cli_override);
        }
        SettingsSection::Font => {
            ui.horizontal(|ui| {
                let slot = begin_reset_slot(ui);
                ui.label("Family");
                egui::ComboBox::from_id_salt("font-family")
                    .selected_text(config.font.family.as_str())
                    .show_ui(ui, |ui| {
                        for fam in FONT_FAMILIES {
                            if ui
                                .selectable_value(&mut config.font.family, fam.to_string(), fam)
                                .changed()
                            {
                                ed.mark();
                            }
                        }
                    });
                if end_reset_slot(ui, slot, "font family", config.font.family != d.font.family) {
                    config.font.family = d.font.family.clone();
                    ed.mark();
                }
            });
            if !FONT_FAMILIES.contains(&config.font.family.as_str()) {
                ui.label("Custom family (not in the preset list):");
                ed.text(ui, "Custom family", &mut config.font.family, &d.font.family);
            }
            ed.f32(
                ui,
                "Size",
                &mut config.font.size,
                crate::config::MIN_FONT_SIZE..=crate::config::MAX_FONT_SIZE,
                d.font.size,
            );
            ed.f32(
                ui,
                "Line height factor",
                &mut config.font.line_height_factor,
                0.5..=3.0,
                d.font.line_height_factor,
            );
            egui::CollapsingHeader::new("Advanced").show(ui, |ui| {
                ed.f32(
                    ui,
                    "Cell width factor",
                    &mut config.font.cell_width_factor,
                    0.3..=1.5,
                    d.font.cell_width_factor,
                );
                ed.f32_or_zero(
                    ui,
                    "Underline factor",
                    &mut config.font.underline_factor,
                    0.0..=0.5,
                    d.font.underline_factor,
                );
            });
        }
        SettingsSection::Window => {
            ed.text(ui, "Title", &mut config.window.title, &d.window.title);
            if config.window.title.trim().is_empty() {
                config.window.title = d.window.title.clone();
                ed.note("Title can't be empty; reset to default".to_string());
                ed.mark();
            }
            ui.label("Size resizes the live window.");
            ed.u32(
                ui,
                "Width",
                &mut config.window.width,
                100..=10_000,
                1,
                d.window.width,
            );
            ed.u32(
                ui,
                "Height",
                &mut config.window.height,
                100..=10_000,
                1,
                d.window.height,
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let slot = begin_reset_slot(ui);
                ui.label("Confirm close");
                egui::ComboBox::from_id_salt("window-confirm-close")
                    .selected_text(config.window.confirm_close.as_str())
                    .show_ui(ui, |ui| {
                        for mode in crate::config::ConfirmCloseMode::ALL {
                            let label = mode.as_str();
                            if ui
                                .selectable_value(
                                    &mut config.window.confirm_close,
                                    label.to_string(),
                                    label,
                                )
                                .changed()
                            {
                                ed.mark();
                            }
                        }
                    });
                if end_reset_slot(
                    ui,
                    slot,
                    "confirm close",
                    config.window.confirm_close != d.window.confirm_close,
                ) {
                    config.window.confirm_close = d.window.confirm_close.clone();
                    ed.mark();
                }
            });
            ui.label(
                egui::RichText::new(
                    "Ask before closing tabs or quitting: \"running\" prompts only \
                     when an active foreground process would be terminated.",
                )
                .small()
                .weak(),
            );
        }
        SettingsSection::Terminal => {
            ui.label("Scrollback and dimensions apply live; running shells keep going.");
            ui.label("Oldest history is evicted at either cap; wide tabs may retain fewer lines. Zero disables history.");
            if let Some((lines, bytes, dropped)) = history_usage {
                ui.label(format!(
                    "Active tab: {lines} history rows · {:.1} MiB retained · {dropped} evicted",
                    bytes as f64 / (1024.0 * 1024.0)
                ));
            }
            ed.usize(
                ui,
                "Scrollback lines",
                &mut config.terminal.scrollback_lines,
                0..=1_000_000,
                0,
                d.terminal.scrollback_lines,
            );
            ed.usize(
                ui,
                "History bytes / tab",
                &mut config.terminal.scrollback_bytes,
                0..=1024 * 1024 * 1024,
                0,
                d.terminal.scrollback_bytes,
            );
            ed.usize(
                ui,
                "Max cells / live buffer",
                &mut config.terminal.max_cells,
                1..=1024 * 1024,
                1,
                d.terminal.max_cells,
            );
            ui.horizontal(|ui| {
                let slot = begin_reset_slot(ui);
                ui.label("Min dim");
                if ui
                    .add(egui::DragValue::new(&mut config.terminal.min_dim).range(1..=100_000))
                    .changed()
                {
                    let (min, max, repaired) = normalize_min_max(
                        config.terminal.min_dim,
                        config.terminal.max_dim,
                        d.terminal.min_dim,
                        d.terminal.max_dim,
                    );
                    config.terminal.min_dim = min;
                    config.terminal.max_dim = max;
                    if repaired {
                        ed.note("Min/max dims repaired (no zero, min ≤ max)".to_string());
                    }
                    ed.mark();
                }
                ui.label("Max dim");
                if ui
                    .add(egui::DragValue::new(&mut config.terminal.max_dim).range(1..=100_000))
                    .changed()
                {
                    let (min, max, repaired) = normalize_min_max(
                        config.terminal.min_dim,
                        config.terminal.max_dim,
                        d.terminal.min_dim,
                        d.terminal.max_dim,
                    );
                    config.terminal.min_dim = min;
                    config.terminal.max_dim = max;
                    if repaired {
                        ed.note("Min/max dims repaired (no zero, min ≤ max)".to_string());
                    }
                    ed.mark();
                }
                if end_reset_slot(
                    ui,
                    slot,
                    "dims",
                    config.terminal.min_dim != d.terminal.min_dim
                        || config.terminal.max_dim != d.terminal.max_dim,
                ) {
                    config.terminal.min_dim = d.terminal.min_dim;
                    config.terminal.max_dim = d.terminal.max_dim;
                    ed.mark();
                }
            });
            ed.usize(
                ui,
                "Tab stop",
                &mut config.terminal.tab_stop,
                1..=64,
                1,
                d.terminal.tab_stop,
            );
            ed.usize(
                ui,
                "Max title chars",
                &mut config.terminal.max_title_chars,
                1..=4096,
                1,
                d.terminal.max_title_chars,
            );
            ui.horizontal(|ui| {
                let slot = begin_reset_slot(ui);
                ui.label("Prompt exit indicators");
                egui::ComboBox::from_id_salt("terminal-prompt-indicators")
                    .selected_text(config.terminal.prompt_indicators.as_str())
                    .show_ui(ui, |ui| {
                        for mode in crate::prompt::PROMPT_INDICATOR_MODES {
                            if ui
                                .selectable_value(
                                    &mut config.terminal.prompt_indicators,
                                    (*mode).to_string(),
                                    *mode,
                                )
                                .changed()
                            {
                                ed.mark();
                            }
                        }
                    });
                if end_reset_slot(
                    ui,
                    slot,
                    "prompt exit indicators",
                    config.terminal.prompt_indicators != d.terminal.prompt_indicators,
                ) {
                    config.terminal.prompt_indicators = d.terminal.prompt_indicators.clone();
                    ed.mark();
                }
            });
            ui.weak(
                "Show left-gutter bars for OSC 133 command status (green = 0, red = error, \
                 blue = running). Hover for exit code or click to select output.",
            );
        }
        SettingsSection::Shell => {
            ui.label("Applies to new tabs; running sessions keep their shell.");
            ed.text(
                ui,
                "Shell (empty = $SHELL)",
                &mut config.shell.shell,
                &d.shell.shell,
            );
            ed.text(ui, "TERM", &mut config.shell.term, &d.shell.term);
            if config.shell.term.trim().is_empty() {
                config.shell.term = d.shell.term.clone();
                ed.note("TERM can't be empty; reset to default".to_string());
                ed.mark();
            }
            ed.text(
                ui,
                "Working dir (empty = $HOME)",
                &mut config.shell.cwd,
                &d.shell.cwd,
            );
        }
        SettingsSection::Session => {
            ui.horizontal(|ui| {
                let slot = begin_reset_slot(ui);
                ui.label("Restore on launch");
                egui::ComboBox::from_id_salt("session-restore")
                    .selected_text(config.session.restore.as_str())
                    .show_ui(ui, |ui| {
                        for &(mode, _) in &SESSION_RESTORE_MODES {
                            if ui
                                .selectable_value(
                                    &mut config.session.restore,
                                    mode.to_string(),
                                    mode,
                                )
                                .changed()
                            {
                                ed.mark();
                            }
                        }
                    });
                if end_reset_slot(
                    ui,
                    slot,
                    "restore on launch",
                    config.session.restore != d.session.restore,
                ) {
                    config.session.restore = d.session.restore.clone();
                    ed.mark();
                }
            });
            ui.add_space(6.0);
            const MODE_COL_WIDTH: f32 = 80.0;
            for &(mode, description) in &SESSION_RESTORE_MODES {
                let active = config.session.restore == mode;
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(MODE_COL_WIDTH, 0.0),
                        egui::Layout::left_to_right(egui::Align::Min),
                        |ui| {
                            let label = if active {
                                egui::RichText::new(mode).strong()
                            } else {
                                egui::RichText::new(mode).weak()
                            };
                            ui.add(egui::Label::new(label).extend());
                        },
                    );
                    ui.vertical(|ui| {
                        let desc = if active {
                            egui::RichText::new(description)
                        } else {
                            egui::RichText::new(description).weak()
                        };
                        ui.add(egui::Label::new(desc).wrap());
                    });
                });
                ui.add_space(2.0);
            }
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);
            ui.weak(
                "• Saved when quitting (Cmd+Q or closing the window) with tabs open; \
                 closing every tab starts fresh.",
            );
            ui.weak(
                "• Running programs are not restored — shells start fresh in their \
                 saved directories.",
            );
        }
        SettingsSection::Cursor => {
            ui.label("Default shape and blinking apply to new tabs; blink timing is live.");
            ed.u64(
                ui,
                "Blink ms",
                &mut config.cursor.blink_ms,
                1..=10_000,
                1,
                d.cursor.blink_ms,
            );
            ed.u64(
                ui,
                "Stop blinking after ms (0 = never)",
                &mut config.cursor.blink_timeout_ms,
                0..=600_000,
                0,
                d.cursor.blink_timeout_ms,
            );
            ui.horizontal(|ui| {
                let slot = begin_reset_slot(ui);
                ui.label("Default shape");
                egui::ComboBox::from_id_salt("cursor-shape")
                    .selected_text(config.cursor.default_shape.as_str())
                    .show_ui(ui, |ui| {
                        for shape in CURSOR_SHAPES {
                            if ui
                                .selectable_value(
                                    &mut config.cursor.default_shape,
                                    shape.to_string(),
                                    shape,
                                )
                                .changed()
                            {
                                ed.mark();
                            }
                        }
                    });
                if end_reset_slot(
                    ui,
                    slot,
                    "cursor shape",
                    config.cursor.default_shape != d.cursor.default_shape,
                ) {
                    config.cursor.default_shape = d.cursor.default_shape.clone();
                    ed.mark();
                }
            });
            {
                let (fixed, repaired) = sanitize_cursor_shape(&config.cursor.default_shape);
                if repaired {
                    ui.colored_label(
                        egui::Color32::YELLOW,
                        format!(
                            "Unknown shape {:?}; using {fixed:?} until fixed.",
                            config.cursor.default_shape
                        ),
                    );
                    config.cursor.default_shape = fixed;
                    ed.note("Cursor shape repaired to block".to_string());
                    ed.mark();
                }
            }
            ed.flag(
                ui,
                "Blinking by default",
                &mut config.cursor.default_blinking,
                true,
            );
            egui::CollapsingHeader::new("Advanced").show(ui, |ui| {
                ed.f32_or_zero(
                    ui,
                    "Underline factor",
                    &mut config.cursor.underline_factor,
                    0.0..=1.0,
                    d.cursor.underline_factor,
                );
                ed.f32(
                    ui,
                    "Bar width factor",
                    &mut config.cursor.bar_width_factor,
                    0.05..=1.0,
                    d.cursor.bar_width_factor,
                );
            });
        }
        SettingsSection::Selection => {
            ed.u64(
                ui,
                "Double-click ms",
                &mut config.selection.double_click_ms,
                0..=5000,
                0,
                d.selection.double_click_ms,
            );
            ed.text(
                ui,
                "Word regex",
                &mut config.selection.word_regex,
                &d.selection.word_regex,
            );
            if !config.selection.word_regex_valid() {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    format!(
                        "Invalid regex {:?}; using default {:?} until fixed.",
                        config.selection.word_regex,
                        crate::config::DEFAULT_WORD_REGEX
                    ),
                );
            }
            ui.weak(
                "Match-words pattern for double-click (triple-click selects the line; \
                 quadruple-click selects OSC 133 command output).",
            );
        }
        SettingsSection::Scrollbar => {
            ed.f32(
                ui,
                "Track width",
                &mut config.scrollbar.track_width,
                2.0..=64.0,
                d.scrollbar.track_width,
            );
            ed.f32(
                ui,
                "Min thumb",
                &mut config.scrollbar.min_thumb,
                4.0..=200.0,
                d.scrollbar.min_thumb,
            );
            ed.f32_or_zero(
                ui,
                "Pad",
                &mut config.scrollbar.pad,
                0.0..=32.0,
                d.scrollbar.pad,
            );
            ed.u64(
                ui,
                "Fade delay ms",
                &mut config.scrollbar.fade_delay_ms,
                0..=10_000,
                0,
                d.scrollbar.fade_delay_ms,
            );
            ed.f32(
                ui,
                "Fade speed",
                &mut config.scrollbar.fade_speed,
                0.1..=50.0,
                d.scrollbar.fade_speed,
            );
        }
        SettingsSection::Tabbar => {
            ed.f32_or_zero(
                ui,
                "Height",
                &mut config.tabbar.height,
                0.0..=200.0,
                d.tabbar.height,
            );
            ed.f32(
                ui,
                "Min tab width",
                &mut config.tabbar.min_tab_width,
                10.0..=1000.0,
                d.tabbar.min_tab_width,
            );
            ed.u8(
                ui,
                "Tab corner radius",
                &mut config.tabbar.corner_radius_tab,
                0..=24,
                d.tabbar.corner_radius_tab,
            );
            ed.u8(
                ui,
                "Bar corner radius",
                &mut config.tabbar.corner_radius_bar,
                0..=24,
                d.tabbar.corner_radius_bar,
            );
            ed.f32_or_zero(
                ui,
                "Inset X",
                &mut config.tabbar.inset_x,
                0.0..=200.0,
                d.tabbar.inset_x,
            );
            ed.f32_or_zero(
                ui,
                "Inset Y",
                &mut config.tabbar.inset_y,
                0.0..=200.0,
                d.tabbar.inset_y,
            );
            ed.f32_or_zero(
                ui,
                "Close reserve",
                &mut config.tabbar.close_reserve,
                0.0..=200.0,
                d.tabbar.close_reserve,
            );
            ed.f32_or_zero(
                ui,
                "Shortcut reserve",
                &mut config.tabbar.shortcut_reserve,
                0.0..=200.0,
                d.tabbar.shortcut_reserve,
            );
            ed.f32_or_zero(ui, "Gap", &mut config.tabbar.gap, 0.0..=200.0, d.tabbar.gap);
            ed.f32(
                ui,
                "Plus diameter",
                &mut config.tabbar.plus_diameter,
                8.0..=200.0,
                d.tabbar.plus_diameter,
            );
            ed.f32_or_zero(
                ui,
                "Plus gap",
                &mut config.tabbar.plus_gap,
                0.0..=200.0,
                d.tabbar.plus_gap,
            );
            ed.usize(
                ui,
                "Max label chars",
                &mut config.tabbar.max_label_chars,
                1..=256,
                1,
                d.tabbar.max_label_chars,
            );
            ed.text(
                ui,
                "Title format",
                &mut config.tabbar.title_format,
                &d.tabbar.title_format,
            );
            ui.weak(
                "Variables: $title (shell OSC), $command (foreground process), \
                 $cwd (working dir), $tab (index). All empty -> Tab N.",
            );
            ed.flag(
                ui,
                "Show a running program's own title",
                &mut config.tabbar.live_title,
                d.tabbar.live_title,
            );
            ui.horizontal(|ui| {
                let slot = begin_reset_slot(ui);
                ui.label("Attention");
                egui::ComboBox::from_id_salt("tabbar-attention")
                    .selected_text(config.tabbar.attention.as_str())
                    .show_ui(ui, |ui| {
                        for mode in ATTENTION_MODES {
                            if ui
                                .selectable_value(
                                    &mut config.tabbar.attention,
                                    mode.to_string(),
                                    mode,
                                )
                                .changed()
                            {
                                ed.mark();
                            }
                        }
                    });
                if end_reset_slot(
                    ui,
                    slot,
                    "attention",
                    config.tabbar.attention != d.tabbar.attention,
                ) {
                    config.tabbar.attention = d.tabbar.attention.clone();
                    ed.mark();
                }
            });
            ui.weak(
                "Unseen tabs glow when they ring the bell, send a notification, \
                 or their program starts waiting on you or finishes.",
            );
            ed.flag(
                ui,
                "Show tab hover tooltip",
                &mut config.tabbar.hover_tooltip,
                d.tabbar.hover_tooltip,
            );
            ui.weak(
                "Hover a tab in the tab bar or background tray to inspect its full \
                 title, running command, CPU usage, and RAM usage.",
            );
        }
        SettingsSection::Panes => {
            ed.f32_or_zero(
                ui,
                "Divider width",
                &mut config.panes.divider_width,
                0.0..=crate::config::MAX_PANE_DIVIDER,
                d.panes.divider_width,
            );
            ed.f32_or_zero(
                ui,
                "Inactive dimming",
                &mut config.panes.inactive_dim,
                0.0..=crate::config::MAX_PANE_DIM,
                d.panes.inactive_dim,
            );
            ed.flag(
                ui,
                "Outline the focused pane",
                &mut config.panes.focus_border,
                d.panes.focus_border,
            );
            ed.usize(
                ui,
                "Resize step (cells)",
                &mut config.panes.resize_step,
                1..=crate::config::MAX_PANE_STEP,
                1,
                d.panes.resize_step,
            );
            ed.flag(
                ui,
                "New splits inherit the working directory",
                &mut config.panes.inherit_cwd,
                d.panes.inherit_cwd,
            );
            ui.weak(
                "Split, focus, resize, zoom, and equalize shortcuts are under Input. \
                 Dragging a divider with the mouse also resizes panes.",
            );
        }
        SettingsSection::Input => {
            for (label, value, fallback) in [
                (
                    "Copy key",
                    &mut config.input.copy_key,
                    d.input.copy_key.as_str(),
                ),
                (
                    "Paste key",
                    &mut config.input.paste_key,
                    d.input.paste_key.as_str(),
                ),
                (
                    "New tab key",
                    &mut config.input.new_tab_key,
                    d.input.new_tab_key.as_str(),
                ),
                (
                    "Close tab key",
                    &mut config.input.close_tab_key,
                    d.input.close_tab_key.as_str(),
                ),
                (
                    "Search key",
                    &mut config.input.search_key,
                    d.input.search_key.as_str(),
                ),
                (
                    "Background key",
                    &mut config.input.background_key,
                    d.input.background_key.as_str(),
                ),
            ] {
                ui.horizontal(|ui| {
                    let slot = begin_reset_slot(ui);
                    ui.label(label);
                    let mut buf = value.clone();
                    if ui
                        .add(egui::TextEdit::singleline(&mut buf).desired_width(28.0))
                        .changed()
                    {
                        *value = sanitize_key_label(&buf, fallback);
                        ed.mark();
                    }
                    if end_reset_slot(ui, slot, label, value.as_str() != fallback) {
                        *value = fallback.to_string();
                        ed.mark();
                    }
                });
            }
            ed.flag(
                ui,
                "Copy on Ctrl+Shift",
                &mut config.input.copy_ctrl_shift,
                true,
            );
            ed.flag(ui, "Copy on Cmd/Super", &mut config.input.copy_super, true);
            ed.flag(
                ui,
                "Paste on Ctrl+Shift",
                &mut config.input.paste_ctrl_shift,
                true,
            );
            ed.flag(
                ui,
                "Paste on Cmd/Super",
                &mut config.input.paste_super,
                true,
            );
            ed.flag(ui, "New tab on Ctrl", &mut config.input.new_tab_ctrl, true);
            ed.flag(
                ui,
                "New tab on Cmd/Super",
                &mut config.input.new_tab_super,
                true,
            );
            ed.flag(
                ui,
                "Close tab on Ctrl+Shift",
                &mut config.input.close_tab_ctrl_shift,
                true,
            );
            ed.flag(
                ui,
                "Close tab on Cmd/Super",
                &mut config.input.close_tab_super,
                true,
            );
            ed.flag(
                ui,
                "Search on Ctrl",
                &mut config.input.search_ctrl,
                d.input.search_ctrl,
            );
            ed.flag(
                ui,
                "Search on Cmd/Super",
                &mut config.input.search_super,
                d.input.search_super,
            );
            ed.flag(
                ui,
                "Zoom on Ctrl",
                &mut config.input.zoom_ctrl,
                d.input.zoom_ctrl,
            );
            ed.flag(
                ui,
                "Zoom on Cmd/Super",
                &mut config.input.zoom_super,
                d.input.zoom_super,
            );
            ed.flag(
                ui,
                "Tab switch on Ctrl",
                &mut config.input.tab_switch_ctrl,
                true,
            );
            ed.flag(
                ui,
                "Tab switch on Cmd/Super",
                &mut config.input.tab_switch_super,
                true,
            );
            ed.flag(
                ui,
                "Background on Ctrl+Shift",
                &mut config.input.background_ctrl_shift,
                true,
            );
            ed.flag(
                ui,
                "Background on Cmd/Super",
                &mut config.input.background_super,
                true,
            );
            ed.flag(
                ui,
                "Peek background on Cmd/Super+Shift",
                &mut config.input.peek_super_shift,
                true,
            );
            ed.flag(
                ui,
                "Peek on Ctrl+Shift+Alt",
                &mut config.input.peek_ctrl_shift_alt,
                false,
            );
            ed.flag(
                ui,
                "Shift+PgUp/Dn scrolls",
                &mut config.input.shift_page_scroll,
                true,
            );
            ed.flag(
                ui,
                "Prompt jump on Cmd/Super+Up/Down",
                &mut config.input.prompt_jump_super,
                d.input.prompt_jump_super,
            );
            ed.flag(
                ui,
                "Prompt jump on Ctrl+Shift+Up/Down",
                &mut config.input.prompt_jump_ctrl_shift,
                d.input.prompt_jump_ctrl_shift,
            );
            ed.f64(
                ui,
                "Lines per tick",
                &mut config.input.lines_per_tick,
                0.1..=100.0,
                d.input.lines_per_tick,
            );
            ed.f32(
                ui,
                "Pixel fallback line height",
                &mut config.input.pixel_fallback_line_height,
                1.0..=200.0,
                d.input.pixel_fallback_line_height,
            );
        }
        SettingsSection::Links => {
            ui.label(
                "Hold the open modifier to underline OSC 8 hyperlinks, detected \
                 URLs (http, https, ftp, mailto, www., and local file://), and \
                 existing local paths; click while holding it to open them. \
                 Remote file:// hosts are refused, and executables or app \
                 bundles are revealed in the file manager instead of launched.",
            );
            ui.horizontal(|ui| {
                let slot = begin_reset_slot(ui);
                ui.label("Open modifier");
                egui::ComboBox::from_id_salt("links-modifier")
                    .selected_text(config.links.open_modifier.as_str())
                    .show_ui(ui, |ui| {
                        for mode in LINK_MODIFIERS {
                            if ui
                                .selectable_value(
                                    &mut config.links.open_modifier,
                                    mode.to_string(),
                                    mode,
                                )
                                .changed()
                            {
                                ed.mark();
                            }
                        }
                    });
                if end_reset_slot(
                    ui,
                    slot,
                    "open modifier",
                    config.links.open_modifier != d.links.open_modifier,
                ) {
                    config.links.open_modifier = d.links.open_modifier.clone();
                    ed.mark();
                }
            });
            ui.horizontal(|ui| {
                let slot = begin_reset_slot(ui);
                ui.label("Underline");
                egui::ComboBox::from_id_salt("links-underline")
                    .selected_text(config.links.underline.as_str())
                    .show_ui(ui, |ui| {
                        for mode in LINK_UNDERLINES {
                            if ui
                                .selectable_value(
                                    &mut config.links.underline,
                                    mode.to_string(),
                                    mode,
                                )
                                .changed()
                            {
                                ed.mark();
                            }
                        }
                    });
                if end_reset_slot(
                    ui,
                    slot,
                    "underline",
                    config.links.underline != d.links.underline,
                ) {
                    config.links.underline = d.links.underline.clone();
                    ed.mark();
                }
            });
            ed.flag(
                ui,
                "Detect plain-text URLs",
                &mut config.links.detect_urls,
                true,
            );
            ed.flag(
                ui,
                "Open local files and paths",
                &mut config.links.open_files,
                true,
            );
            ui.add_enabled_ui(config.links.open_files, |ui| {
                ed.flag(
                    ui,
                    "Detect plain-text paths",
                    &mut config.links.detect_paths,
                    true,
                );
                ed.text(
                    ui,
                    "File opener (empty = OS default)",
                    &mut config.links.file_opener,
                    &d.links.file_opener,
                );
                ui.label(
                    egui::RichText::new(
                        "Optional command template supporting {path}, {line}, {col} \
                         (for example: code -g {path}:{line}:{col} or zed {path}:{line}:{col}).",
                    )
                    .small()
                    .weak(),
                );
            });
        }
        SettingsSection::Clipboard => {
            ui.label(
                "OSC 52 lets terminal programs (tmux, nvim, …) read and write \
                 the system clipboard. Writes are convenient; reads expose the \
                 clipboard to any program, so they are opt-in.",
            );
            ui.horizontal(|ui| {
                let slot = begin_reset_slot(ui);
                ui.label("OSC 52 access");
                egui::ComboBox::from_id_salt("clipboard-osc52")
                    .selected_text(config.clipboard.osc52.as_str())
                    .show_ui(ui, |ui| {
                        for mode in OSC52_MODES {
                            if ui
                                .selectable_value(
                                    &mut config.clipboard.osc52,
                                    mode.to_string(),
                                    mode,
                                )
                                .changed()
                            {
                                ed.mark();
                            }
                        }
                    });
                if end_reset_slot(
                    ui,
                    slot,
                    "OSC 52 access",
                    config.clipboard.osc52 != d.clipboard.osc52,
                ) {
                    config.clipboard.osc52 = d.clipboard.osc52.clone();
                    ed.mark();
                }
            });
        }
        SettingsSection::Logs => {
            ui.label(
                "Recorded in memory for the Logs window (Ctrl/Cmd+Shift+L or \
                 Help > Logs…). The level applies to cometty's own logs; \
                 other crates are held to warnings unless the filter below \
                 says otherwise. Terminal output on stderr still follows \
                 RUST_LOG.",
            );
            ui.horizontal(|ui| {
                let slot = begin_reset_slot(ui);
                ui.label("Record level");
                egui::ComboBox::from_id_salt("log-level")
                    .selected_text(config.log.level.as_str())
                    .show_ui(ui, |ui| {
                        for name in LOG_LEVELS {
                            if ui
                                .selectable_value(&mut config.log.level, name.to_string(), name)
                                .changed()
                            {
                                ed.mark();
                            }
                        }
                    });
                if end_reset_slot(ui, slot, "log level", config.log.level != d.log.level) {
                    config.log.level = d.log.level.clone();
                    ed.mark();
                }
            });
            egui::CollapsingHeader::new("Advanced").show(ui, |ui| {
                ed.text(ui, "Filter", &mut config.log.filter, &d.log.filter);
                ui.label(
                    egui::RichText::new(
                        "RUST_LOG syntax, e.g. cometty=debug,wgpu=debug,warn \
                         (empty = cometty=<level>,warn)",
                    )
                    .small()
                    .weak(),
                );
                ed.usize(
                    ui,
                    "Buffer lines",
                    &mut config.log.buffer_lines,
                    MIN_LOG_BUFFER_LINES..=MAX_LOG_BUFFER_LINES,
                    MIN_LOG_BUFFER_LINES,
                    d.log.buffer_lines,
                );
            });
        }
        SettingsSection::Updates => return show_updates_section(ui, config, update_status, ed),
    }
    false
}

/// Updates section: the `[update] enabled` toggle, read-only status from
/// [`UpdateStatusView`], and a manual "Check for updates" button. The toggle
/// goes through [`Edit`], so the post-frame path live-applies it and
/// `ConfigSaver` persists it; the button returns `true` on click without
/// mutating `config`, and the panel never touches updater state directly.
fn show_updates_section(
    ui: &mut egui::Ui,
    config: &mut Config,
    status: &UpdateStatusView,
    ed: &mut Edit,
) -> bool {
    let d = Config::default();
    ui.label(
        "Checks GitHub for new Cometty releases at launch and once a day. \
         When running from the app bundle, a verified update is downloaded \
         in the background and installed only after you choose \
         \"Restart to update\".",
    );
    ed.flag(
        ui,
        "Check for updates automatically",
        &mut config.update.enabled,
        d.update.enabled,
    );
    ui.separator();
    if !status.version.is_empty() {
        ui.label(format!("Current version: {}", status.version));
    }
    if !status.mode.is_empty() {
        ui.weak(status.mode.as_str());
    }
    if let Some(outcome) = &status.last_outcome {
        ui.label(format!("Last check: {outcome}"));
    }
    ui.add_space(4.0);
    let enabled = status.check_button == CheckButtonState::Enabled;
    let resp = ui.add_enabled(enabled, egui::Button::new("Check for updates"));
    let clicked = resp.clicked();
    match status.check_button {
        CheckButtonState::Enabled => {
            resp.on_hover_text("Check GitHub for a new release now");
        }
        CheckButtonState::Busy => {
            resp.on_disabled_hover_text("An update check or install is already in progress.");
        }
        CheckButtonState::Staged => {
            resp.on_disabled_hover_text(
                "An update is already staged; restart Cometty to install it.",
            );
        }
        CheckButtonState::Unavailable => {
            resp.on_disabled_hover_text("Update checks are unavailable for non-X.Y.Z builds.");
        }
    }
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::settings::AppStartup;

    /// A headless egui frame proves every section lays out (and that
    /// `SettingsSection::ALL` reaches it).
    #[test]
    fn sections_lay_out_headless() {
        for section in SettingsSection::ALL {
            section_lays_out_headless(section);
        }
    }

    fn panel(section: SettingsSection) -> SettingsPanel {
        let mut settings = SettingsPanel::new(AppStartup {
            config_path_override: None,
            cli_theme: None,
            config_corrupt: false,
        });
        settings.open = true;
        settings.section = section;
        settings
    }

    fn raw_input_sized(size: egui::Vec2, events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        }
    }

    fn raw_input(events: Vec<egui::Event>) -> egui::RawInput {
        raw_input_sized(egui::vec2(1024.0, 768.0), events)
    }

    #[test]
    fn window_rect_clamps_between_min_max_and_viewport_fit() {
        let cases = [
            // Large screen: capped at MAX_SIZE.
            (egui::vec2(2560.0, 1440.0), MAX_SIZE),
            // Mixed: width hits MAX_SIZE while height stays at 80%.
            (egui::vec2(1024.0, 768.0), egui::vec2(MAX_SIZE.x, 614.4)),
            // Default main window: 80% sits between MIN_SIZE and MAX_SIZE.
            (egui::vec2(800.0, 600.0), egui::vec2(640.0, 480.0)),
            // Small window: floored at MIN_SIZE while it still fits.
            (egui::vec2(620.0, 440.0), MIN_SIZE),
            // Tiny window: shrinks to viewport minus EDGE_PAD on each side.
            (egui::vec2(400.0, 300.0), egui::vec2(384.0, 284.0)),
            // Degenerate viewport: stays positive without panicking.
            (egui::vec2(10.0, 10.0), egui::vec2(1.0, 1.0)),
        ];
        for (viewport, expected) in cases {
            let area = egui::Rect::from_min_size(egui::Pos2::ZERO, viewport);
            let rect = settings_window_rect(area);
            assert!(
                (rect.size() - expected).length() < 1e-3,
                "viewport {viewport:?}: got {:?}, expected {expected:?}",
                rect.size()
            );
            assert!(
                (rect.center() - area.center()).length() < 1e-3,
                "viewport {viewport:?}: expected centered at {:?}, got {:?}",
                area.center(),
                rect.center()
            );
        }
    }

    /// On a large viewport, no section (nor banners, notices, errors, or a
    /// long config path in the footer) may push the painted window past
    /// `MAX_SIZE` or shrink it off-center, and shrinking the viewport later
    /// shrinks the dialog cleanly with it.
    #[test]
    fn large_viewport_caps_painted_window_size_for_every_section() {
        let viewport = egui::vec2(2560.0, 1440.0);
        let expected = settings_window_rect(egui::Rect::from_min_size(egui::Pos2::ZERO, viewport));
        let long_path = std::path::PathBuf::from(
            "/Users/example/very/deeply/nested/workspace/configuration/directory/structure/for/testing/cometty/config.toml",
        );
        for section in SettingsSection::ALL {
            let mut settings = SettingsPanel::new(AppStartup {
                config_path_override: Some(long_path.clone()),
                cli_theme: Some("gruvbox".to_string()),
                config_corrupt: true,
            });
            settings.open = true;
            settings.section = section;
            settings.notice = Some("Section reset to defaults".to_string());
            settings.last_error = Some("Save failed: permission denied".to_string());
            let mut config = Config::default();
            let ctx = egui::Context::default();
            // Two frames: first sizes the window and panels, second paints them.
            let mut shapes = Vec::new();
            for _ in 0..2 {
                let mut output = ctx.run_ui(raw_input_sized(viewport, Vec::new()), |ui| {
                    let _ = show_settings(ui.ctx(), &mut settings, &mut config);
                });
                output.textures_delta.clear();
                shapes = std::mem::take(&mut output.shapes);
            }
            let rect = ctx
                .memory(|m| m.area_rect(egui::Id::new("settings-window")))
                .expect("settings window area rect recorded");
            assert!(
                (rect.size() - expected.size()).length() <= 1.0,
                "{}: size {:?} differed from expected {:?}",
                section.title(),
                rect.size(),
                expected.size()
            );
            assert!(
                (rect.center() - expected.center()).length() <= 1.0,
                "{}: center {:?} drifted from {:?}",
                section.title(),
                rect.center(),
                expected.center()
            );
            let footer_pos =
                text_pos(&shapes, "Reset all to defaults").expect("footer button painted");
            assert!(
                rect.contains(footer_pos),
                "{}: footer button {footer_pos:?} outside window {rect:?}",
                section.title()
            );
        }

        // Resizing down from a large viewport through medium and small sizes
        // shrinks and re-centers the already-open window cleanly.
        let mut settings = panel(SettingsSection::Input);
        let mut config = Config::default();
        let ctx = egui::Context::default();
        for next_viewport in [
            egui::vec2(2560.0, 1440.0),
            egui::vec2(1024.0, 768.0),
            egui::vec2(800.0, 600.0),
            egui::vec2(620.0, 440.0),
        ] {
            let target =
                settings_window_rect(egui::Rect::from_min_size(egui::Pos2::ZERO, next_viewport));
            for _ in 0..2 {
                let mut output = ctx.run_ui(raw_input_sized(next_viewport, Vec::new()), |ui| {
                    let _ = show_settings(ui.ctx(), &mut settings, &mut config);
                });
                output.textures_delta.clear();
            }
            let rect = ctx
                .memory(|m| m.area_rect(egui::Id::new("settings-window")))
                .expect("settings window area rect recorded");
            assert!(
                (rect.size() - target.size()).length() <= 1.0,
                "resize to {next_viewport:?}: size {:?} differed from {:?}",
                rect.size(),
                target.size()
            );
            assert!(
                (rect.center() - target.center()).length() <= 1.0,
                "resize to {next_viewport:?}: center {:?} drifted from {:?}",
                rect.center(),
                target.center()
            );
        }
    }

    /// One headless frame; returns painted shapes and panel actions.
    /// Texture deltas are cleared (epaint asserts they were handled on drop).
    fn run_frame(
        ctx: &egui::Context,
        settings: &mut SettingsPanel,
        config: &mut Config,
        events: Vec<egui::Event>,
    ) -> (Vec<egui::epaint::ClippedShape>, SettingsUiOutput) {
        let mut out = SettingsUiOutput::default();
        let mut output = ctx.run_ui(raw_input(events), |ui| {
            out = show_settings(ui.ctx(), settings, config);
        });
        output.textures_delta.clear();
        (std::mem::take(&mut output.shapes), out)
    }

    fn click_at(
        ctx: &egui::Context,
        settings: &mut SettingsPanel,
        config: &mut Config,
        pos: egui::Pos2,
    ) -> SettingsUiOutput {
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut combined = SettingsUiOutput::default();
        for events in [
            vec![egui::Event::PointerMoved(pos)],
            vec![press(true)],
            vec![press(false)],
        ] {
            let out = run_frame(ctx, settings, config, events).1;
            combined.changed |= out.changed;
            combined.check_updates |= out.check_updates;
        }
        combined
    }

    /// Screen position of the first painted text run equal to `text`.
    fn text_pos(shapes: &[egui::epaint::ClippedShape], text: &str) -> Option<egui::Pos2> {
        fn find(shape: &egui::Shape, text: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    Some(t.pos + t.galley.rect.center().to_vec2())
                }
                egui::Shape::Vec(v) => v.iter().find_map(|s| find(s, text)),
                _ => None,
            }
        }
        shapes.iter().find_map(|c| find(&c.shape, text))
    }

    /// Status labels and the check button render from `UpdateStatusView` only
    /// (no controller).
    #[test]
    fn updates_section_shows_status_labels() {
        let mut settings = panel(SettingsSection::Updates);
        settings.update_status = UpdateStatusView {
            version: "0.4.0".into(),
            mode: "Running from Cargo: notices only.".into(),
            last_outcome: Some("up to date".into()),
            check_button: CheckButtonState::Enabled,
        };
        let mut config = Config::default();
        let ctx = egui::Context::default();
        let _ = run_frame(&ctx, &mut settings, &mut config, Vec::new());
        let (shapes, out) = run_frame(&ctx, &mut settings, &mut config, Vec::new());
        assert!(!out.changed, "painting status alone is not an edit");
        assert!(!out.check_updates, "painting status does not trigger check");
        for text in [
            "Current version: 0.4.0",
            "Running from Cargo: notices only.",
            "Last check: up to date",
            "Check for updates",
        ] {
            assert!(text_pos(&shapes, text).is_some(), "{text} painted");
        }
    }

    /// Clicking the checkbox flips `[update] enabled` and reports `changed`,
    /// which is what drives `apply_settings_changes` + `ConfigSaver`.
    #[test]
    fn updates_checkbox_toggles_enabled_and_reports_change() {
        let mut settings = panel(SettingsSection::Updates);
        let mut config = Config::default();
        assert!(config.update.enabled);
        let ctx = egui::Context::default();
        let _ = run_frame(&ctx, &mut settings, &mut config, Vec::new());
        let (shapes, _) = run_frame(&ctx, &mut settings, &mut config, Vec::new());
        let pos =
            text_pos(&shapes, "Check for updates automatically").expect("checkbox label painted");
        let out = click_at(&ctx, &mut settings, &mut config, pos);
        assert!(out.changed, "toggle reports a change");
        assert!(!out.check_updates, "toggle does not trigger manual check");
        assert!(!config.update.enabled, "toggle cleared enabled");
    }

    /// Clicking "Check for updates" while enabled reports `check_updates`
    /// without mutating `Config` (so `ConfigSaver` and shaping caches stay
    /// untouched).
    #[test]
    fn updates_check_button_reports_action_without_mutating_config() {
        let mut settings = panel(SettingsSection::Updates);
        settings.update_status.check_button = CheckButtonState::Enabled;
        let mut config = Config::default();
        let before = config.clone();
        let ctx = egui::Context::default();
        let _ = run_frame(&ctx, &mut settings, &mut config, Vec::new());
        let (shapes, _) = run_frame(&ctx, &mut settings, &mut config, Vec::new());
        let pos = text_pos(&shapes, "Check for updates").expect("button painted");
        let out = click_at(&ctx, &mut settings, &mut config, pos);
        assert!(out.check_updates, "button click reported");
        assert!(!out.changed, "clicking check does not edit config");
        assert_eq!(config, before);
    }

    /// Non-enabled button states render disabled and ignore clicks.
    #[test]
    fn updates_check_button_ignores_clicks_when_disabled() {
        for state in [
            CheckButtonState::Busy,
            CheckButtonState::Staged,
            CheckButtonState::Unavailable,
        ] {
            let mut settings = panel(SettingsSection::Updates);
            settings.update_status.check_button = state;
            let mut config = Config::default();
            let ctx = egui::Context::default();
            let _ = run_frame(&ctx, &mut settings, &mut config, Vec::new());
            let (shapes, _) = run_frame(&ctx, &mut settings, &mut config, Vec::new());
            let pos = text_pos(&shapes, "Check for updates").expect("button painted");
            let out = click_at(&ctx, &mut settings, &mut config, pos);
            assert!(!out.check_updates, "disabled in {state:?}");
            assert!(!out.changed, "disabled in {state:?}");
        }
    }

    /// Clicking another 1-click theme button updates `config.theme.name` and
    /// reports `changed`; clicking the already-active theme is a no-op.
    #[test]
    fn theme_buttons_switch_in_one_click_and_ignore_reselecting_active() {
        let mut settings = panel(SettingsSection::Theme);
        let mut config = Config::default();
        assert_eq!(config.theme.name, "tokyo-night");
        let ctx = egui::Context::default();
        let _ = run_frame(&ctx, &mut settings, &mut config, Vec::new());
        let (shapes, out) = run_frame(&ctx, &mut settings, &mut config, Vec::new());
        assert!(!out.changed, "painting preview alone does not edit config");

        let vscode_pos = text_pos(&shapes, "vscode").expect("vscode theme button painted");
        let out = click_at(&ctx, &mut settings, &mut config, vscode_pos);
        assert!(out.changed, "clicking another theme reports a change");
        assert_eq!(config.theme.name, "vscode");
        assert!(
            ctx.memory(|m| m.focused()).is_none(),
            "theme buttons stay non-focusable"
        );

        // Re-clicking the active theme button does not mark a change.
        let (shapes, _) = run_frame(&ctx, &mut settings, &mut config, Vec::new());
        let vscode_pos = text_pos(&shapes, "vscode").expect("vscode theme button painted");
        let out = click_at(&ctx, &mut settings, &mut config, vscode_pos);
        assert!(!out.changed, "re-clicking active theme is a no-op");
        assert_eq!(config.theme.name, "vscode");

        // Toggling "Brighten bold ANSI colors" updates `config.theme.bold_is_bright`.
        assert!(config.theme.bold_is_bright);
        let bold_pos = text_pos(&shapes, "Brighten bold ANSI colors")
            .expect("bold_is_bright checkbox painted");
        let out = click_at(&ctx, &mut settings, &mut config, bold_pos);
        assert!(out.changed, "toggling bold_is_bright reports a change");
        assert!(!config.theme.bold_is_bright);
    }

    fn has_rect_fill(shapes: &[egui::epaint::ClippedShape], color: egui::Color32) -> bool {
        fn find(shape: &egui::Shape, color: egui::Color32) -> bool {
            match shape {
                egui::Shape::Rect(r) => r.fill == color,
                egui::Shape::Vec(v) => v.iter().any(|s| find(s, color)),
                _ => false,
            }
        }
        shapes.iter().any(|c| find(&c.shape, color))
    }

    /// Preview paints the selected theme's colors (including tiny chrome and
    /// ANSI palette) without mutating config, handles unknown theme names, and
    /// previews the saved selection even when a CLI `--theme` override is set.
    #[test]
    fn theme_preview_renders_selected_theme_and_handles_unknown_and_cli_override() {
        let settled_frame = |ctx: &egui::Context,
                             settings: &mut SettingsPanel,
                             config: &mut Config|
         -> (Vec<egui::epaint::ClippedShape>, SettingsUiOutput) {
            let mut out = SettingsUiOutput::default();
            for t in [0.0_f64, 1.0] {
                let mut input = raw_input(Vec::new());
                input.time = Some(t);
                let mut full = ctx.run_ui(input, |ui| {
                    out = show_settings(ui.ctx(), settings, config);
                });
                full.textures_delta.clear();
                if t == 1.0 {
                    return (std::mem::take(&mut full.shapes), out);
                }
            }
            unreachable!()
        };

        for theme in crate::theme::Theme::all() {
            let mut settings = panel(SettingsSection::Theme);
            let mut config = Config::default();
            config.theme.name = theme.name.to_string();
            let before = config.clone();
            let ctx = egui::Context::default();
            let (shapes, out) = settled_frame(&ctx, &mut settings, &mut config);
            assert!(
                !out.changed,
                "preview for {} does not edit config",
                theme.name
            );
            assert_eq!(config, before);
            assert!(text_pos(&shapes, "Preview").is_some(), "caption painted");
            assert!(
                text_pos(&shapes, "zsh | ~/app").is_some(),
                "tiny chrome tab painted for {}",
                theme.name
            );
            assert!(
                text_pos(&shapes, "Normal").is_some() && text_pos(&shapes, "Bright").is_some(),
                "palette labels painted for {}",
                theme.name
            );
            assert!(
                has_rect_fill(&shapes, theme.background.as_egui_color()),
                "preview canvas uses {} background",
                theme.name
            );
            assert!(
                has_rect_fill(&shapes, theme.tab_active_bg.as_egui_color()),
                "preview chrome uses {} active tab color",
                theme.name
            );
            assert!(
                has_rect_fill(&shapes, theme.scrollbar_thumb.as_egui_color()),
                "preview chrome uses {} scrollbar thumb color",
                theme.name
            );
            for (idx, rgb) in theme.palette.iter().enumerate() {
                assert!(
                    has_rect_fill(&shapes, rgb.as_egui_color()),
                    "preview palette swatch {idx} painted for {}",
                    theme.name
                );
            }
        }

        // Unknown theme name omits the preview card cleanly.
        let mut settings = panel(SettingsSection::Theme);
        let mut config = Config::default();
        config.theme.name = "solarized".to_string();
        let ctx = egui::Context::default();
        let (shapes, _) = settled_frame(&ctx, &mut settings, &mut config);
        assert!(text_pos(&shapes, "No built-in preview for unknown theme.").is_some());
        assert!(text_pos(&shapes, "zsh | ~/app").is_none());

        // CLI override still previews the saved selection with an explanatory caption.
        let mut settings = SettingsPanel::new(AppStartup {
            config_path_override: None,
            cli_theme: Some("vscode".to_string()),
            config_corrupt: false,
        });
        settings.open = true;
        settings.section = SettingsSection::Theme;
        let mut config = Config::default();
        config.theme.name = "tomorrow-night".to_string();
        let ctx = egui::Context::default();
        let (shapes, _) = settled_frame(&ctx, &mut settings, &mut config);
        assert!(
            text_pos(
                &shapes,
                "Preview: tomorrow-night (saved selection; live session uses --theme)"
            )
            .is_some()
        );
        assert!(has_rect_fill(
            &shapes,
            crate::theme::Theme::tomorrow_night()
                .background
                .as_egui_color()
        ));
    }

    #[test]
    fn session_section_lists_every_restore_mode_without_clipping() {
        fn collect_texts<'a>(
            shape: &'a egui::Shape,
            clip: egui::Rect,
            out: &mut Vec<(&'a str, egui::Rect, egui::Rect, usize)>,
        ) {
            match shape {
                egui::Shape::Text(t) => {
                    let rect = t.galley.rect.translate(t.pos.to_vec2());
                    out.push((t.galley.text(), rect, clip, t.galley.rows.len()));
                }
                egui::Shape::Vec(v) => {
                    for child in v {
                        collect_texts(child, clip, out);
                    }
                }
                _ => {}
            }
        }

        for viewport in [
            egui::vec2(620.0, 440.0),
            egui::vec2(800.0, 600.0),
            egui::vec2(1024.0, 768.0),
        ] {
            let mut settings = panel(SettingsSection::Session);
            let mut config = Config::default();
            let ctx = egui::Context::default();
            let mut shapes = Vec::new();
            for _ in 0..2 {
                let mut output = ctx.run_ui(raw_input_sized(viewport, Vec::new()), |ui| {
                    let _ = show_settings(ui.ctx(), &mut settings, &mut config);
                });
                output.textures_delta.clear();
                shapes = std::mem::take(&mut output.shapes);
            }

            let mut texts = Vec::new();
            for cs in &shapes {
                collect_texts(&cs.shape, cs.clip_rect, &mut texts);
            }

            for &(mode, description) in &SESSION_RESTORE_MODES {
                let desc_entry = texts
                    .iter()
                    .find(|(text, _, _, _)| *text == description)
                    .unwrap_or_else(|| {
                        panic!("viewport {viewport:?}: missing description for mode {mode:?}")
                    });
                assert!(
                    desc_entry.1.max.x <= desc_entry.2.max.x + 1.0,
                    "viewport {viewport:?}: description for {mode:?} overflows clip right ({} > {})",
                    desc_entry.1.max.x,
                    desc_entry.2.max.x
                );

                // The mode label in the legend (aligned on the same top y as
                // its description, not the ComboBox value) stays on one line
                // and doesn't overlap the description column.
                let mode_entry = texts
                    .iter()
                    .find(|(text, rect, _, _)| {
                        *text == mode && (rect.min.y - desc_entry.1.min.y).abs() <= 2.0
                    })
                    .unwrap_or_else(|| {
                        panic!("viewport {viewport:?}: missing top-aligned mode label for {mode:?}")
                    });
                assert_eq!(
                    mode_entry.3, 1,
                    "viewport {viewport:?}: mode label {mode:?} wrapped unexpectedly"
                );
                assert!(
                    mode_entry.1.max.x < desc_entry.1.min.x,
                    "viewport {viewport:?}: mode label {mode:?} overlaps description ({:?} vs {:?})",
                    mode_entry.1,
                    desc_entry.1
                );
            }
        }
    }

    fn section_lays_out_headless(section: SettingsSection) {
        let mut settings = panel(section);
        let mut config = Config::default();
        let ctx = egui::Context::default();
        let input = || raw_input(Vec::new());
        // First frame sizes the window, second paints it.
        let mut output = ctx.run_ui(input(), |ui| {
            let _ = show_settings(ui.ctx(), &mut settings, &mut config);
        });
        output.textures_delta.clear();
        let mut output = ctx.run_ui(input(), |ui| {
            let _ = show_settings(ui.ctx(), &mut settings, &mut config);
        });
        assert!(
            !output.shapes.is_empty(),
            "{} section paints",
            section.title()
        );
        output.textures_delta.clear();
    }
}
