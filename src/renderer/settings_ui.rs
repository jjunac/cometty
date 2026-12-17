//! Settings panel widgets (egui overlay).
//!
//! Drawn inside the overlay's single egui pass: the entry point lives in
//! the native OS menu bar (`Cometty > Settings`, plus `Ctrl+,` / `Cmd+,`),
//! so this module only draws the sidebar + detail window when open. All
//! edits mutate [`Config`] in place and report back through `changed`; the
//! app live-applies the diff and auto-saves afterwards.

use super::theme_preview;
use crate::app::settings::{
    CheckButtonState, SettingsPanel, SettingsSection, UpdateStatusView, is_known_theme, reset_all,
    reset_section,
};
use crate::config::{Config, DEFAULT_WORD_REGEX, WORD_REGEX_PRESETS, is_valid_word_regex};
use crate::settings_meta::{
    Custom, Phase, Row, SectionVisitor, Settings, Widget, is_default, reset_row, sanitize_row,
};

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
                                config.visit_section(
                                    section,
                                    &mut ShowSection {
                                        ui,
                                        ed: Edit {
                                            changed: &mut changed,
                                            notice: &mut settings.notice,
                                        },
                                        cli_override,
                                        history_usage: settings.history_usage,
                                    },
                                );
                                check_updates |= show_section_footer(
                                    ui,
                                    section,
                                    cli_override,
                                    config,
                                    &settings.update_status,
                                );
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

impl Edit<'_> {
    fn mark(&mut self) {
        *self.changed = true;
    }

    fn note(&mut self, msg: String) {
        *self.notice = Some(msg);
    }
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

/// Renders the visited section's [`Settings::ROWS`] generically.
struct ShowSection<'u, 'e> {
    ui: &'u mut egui::Ui,
    ed: Edit<'e>,
    cli_override: bool,
    history_usage: Option<(usize, usize, u64)>,
}

impl SectionVisitor<SettingsSection> for ShowSection<'_, '_> {
    fn visit<S: Settings>(&mut self, section: SettingsSection, s: &mut S) {
        let ui = &mut *self.ui;
        if let Some(intro) = S::INTRO {
            ui.label(intro);
        }
        if section == SettingsSection::Terminal
            && let Some((lines, bytes, dropped)) = self.history_usage
        {
            ui.label(format!(
                "Active tab: {lines} history rows · {:.1} MiB retained · {dropped} evicted",
                bytes as f64 / (1024.0 * 1024.0)
            ));
        }
        let mut d = S::default();
        for rows in S::ROWS.chunk_by(|a, b| a.group == b.group) {
            let mut show = |ui: &mut egui::Ui| {
                for row in rows {
                    show_row(ui, &mut self.ed, self.cli_override, row, s, &mut d);
                }
            };
            match rows[0].group {
                Some(group) => {
                    egui::CollapsingHeader::new(group)
                        .id_salt((section.title(), group))
                        .show(ui, show);
                }
                None => show(ui),
            }
        }
    }
}

fn show_row<S>(
    ui: &mut egui::Ui,
    ed: &mut Edit,
    cli_override: bool,
    row: &Row<S>,
    s: &mut S,
    d: &mut S,
) {
    let enabled = row.enabled_if.is_none_or(|enabled| enabled(s));
    ui.add_enabled_ui(enabled, |ui| {
        if let Widget::Custom(Custom::ThemeName(get)) = &row.widget {
            let name = get(s);
            if cli_override {
                ui.label(
                    "Color theme edits save to the file; the live session keeps \
                     the CLI theme until relaunch without --theme.",
                );
            }
            if !is_known_theme(name) {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    format!("Unknown theme {name:?}; pick one or type a name."),
                );
            }
        }
        let mut changed = ui
            .horizontal(|ui| {
                let slot = begin_reset_slot(ui);
                let changed = row_widget(ui, row, s);
                if end_reset_slot(ui, slot, row.label, !is_default(row, s, d)) {
                    reset_row(row, s, d);
                    ed.mark();
                }
                changed
            })
            .inner;
        changed |= row_extras(ui, row, s);
        if changed {
            if let Some(reason) = sanitize_row(row, s, d, Phase::Edit) {
                ed.note(format!("{} {reason}; repaired", row.label));
            }
            ed.mark();
        }
        if let Some(hint) = row.hint {
            ui.label(egui::RichText::new(hint).small().weak());
        }
    });
}

fn drag<T: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut T,
    range: &std::ops::RangeInclusive<T>,
) -> bool {
    ui.label(label);
    let speed = if T::INTEGRAL { 1.0 } else { 0.1 };
    ui.add(
        egui::DragValue::new(value)
            .range(range.clone())
            .speed(speed),
    )
    .changed()
}

/// The row's main widget (right of the reset slot). Returns whether it
/// changed the value.
fn row_widget<S>(ui: &mut egui::Ui, row: &Row<S>, s: &mut S) -> bool {
    let label = row.label;
    match &row.widget {
        Widget::F32(n) => drag(ui, label, (n.get)(s), &n.range),
        Widget::F64(n) => drag(ui, label, (n.get)(s), &n.range),
        Widget::U8(n) => drag(ui, label, (n.get)(s), &n.range),
        Widget::U32(n) => drag(ui, label, (n.get)(s), &n.range),
        Widget::U64(n) => drag(ui, label, (n.get)(s), &n.range),
        Widget::Usize(n) => drag(ui, label, (n.get)(s), &n.range),
        Widget::Flag(get) => ui.checkbox(get(s), label).changed(),
        Widget::Text { get, .. } => {
            ui.label(label);
            ui.text_edit_singleline(get(s)).changed()
        }
        Widget::Custom(Custom::WordRegex(get)) => {
            ui.label(label);
            let pattern = get(s);
            let preset = WORD_REGEX_PRESETS
                .iter()
                .find(|(_, p)| *p == pattern.as_str())
                .map_or("Custom", |(name, _)| name);
            let mut changed = false;
            egui::ComboBox::from_id_salt(("settings-word-regex", label))
                .selected_text(preset)
                .show_ui(ui, |ui| {
                    for &(name, p) in WORD_REGEX_PRESETS {
                        if ui.selectable_label(pattern.as_str() == p, name).clicked()
                            && pattern.as_str() != p
                        {
                            *pattern = p.to_owned();
                            changed = true;
                        }
                    }
                });
            changed | ui.text_edit_singleline(pattern).changed()
        }
        Widget::Choice { get, options, .. } => {
            ui.label(label);
            let value = get(s);
            let mut changed = false;
            egui::ComboBox::from_id_salt(("settings-choice", label))
                .selected_text(value.as_str())
                .show_ui(ui, |ui| {
                    for &opt in options.iter() {
                        changed |= ui.selectable_value(value, opt.to_string(), opt).changed();
                    }
                });
            changed
        }
        Widget::KeyLabel(get) => {
            ui.label(label);
            ui.add(egui::TextEdit::singleline(get(s)).desired_width(28.0))
                .changed()
        }
        Widget::Custom(Custom::ThemeName(get)) => {
            ui.label(label);
            let name = get(s);
            let mut changed = false;
            ui.horizontal_wrapped(|ui| {
                for theme in crate::theme::Theme::all() {
                    let selected = *name == theme.name;
                    if theme_preview::theme_button(ui, theme.name, selected) && !selected {
                        *name = theme.name.to_string();
                        changed = true;
                    }
                }
            });
            changed
        }
        Widget::Custom(Custom::DimPair(min, max)) => {
            ui.label(label);
            let range = 1..=usize::from(u16::MAX);
            let min_changed = ui
                .add(egui::DragValue::new(min(s)).range(range.clone()))
                .changed();
            let max_changed = ui.add(egui::DragValue::new(max(s)).range(range)).changed();
            min_changed || max_changed
        }
        Widget::Custom(Custom::StringList(get)) => string_list(ui, label, get(s)),
    }
}

/// Removable chips plus an add field. The draft lives in egui temp memory so
/// a partially typed name never reaches the config.
fn string_list(ui: &mut egui::Ui, label: &str, list: &mut Vec<String>) -> bool {
    ui.label(label);
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        let mut remove = None;
        for (i, name) in list.iter().enumerate() {
            if ui
                .button(format!("{name}  ×"))
                .on_hover_text(format!("Remove {name}"))
                .clicked()
            {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            list.remove(i);
            changed = true;
        }
        let id = egui::Id::new(("settings-string-list", label));
        let mut draft = ui.data_mut(|d| d.get_temp::<String>(id).unwrap_or_default());
        let field = ui.add(
            egui::TextEdit::singleline(&mut draft)
                .hint_text("add program")
                .desired_width(110.0),
        );
        let submitted = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let add = ui
            .add_enabled(!draft.trim().is_empty(), egui::Button::new("Add"))
            .clicked();
        if submitted || add {
            let name = draft.trim();
            if !name.is_empty() && !list.iter().any(|e| e == name) {
                list.push(name.to_owned());
                changed = true;
            }
            draft.clear();
        }
        ui.data_mut(|d| d.insert_temp(id, draft));
    });
    changed
}

/// Follow-up lines under a row: custom-value fields and validity warnings.
fn row_extras<S>(ui: &mut egui::Ui, row: &Row<S>, s: &mut S) -> bool {
    let custom_field = |ui: &mut egui::Ui, label: &str, value: &mut String| {
        ui.horizontal(|ui| {
            ui.add_space(RESET_SLOT_WIDTH + ui.spacing().item_spacing.x);
            ui.label(label);
            ui.text_edit_singleline(value).changed()
        })
        .inner
    };
    match &row.widget {
        Widget::Custom(Custom::ThemeName(get)) if !is_known_theme(get(s)) => {
            custom_field(ui, "Custom name", get(s))
        }
        Widget::Choice {
            get,
            options,
            free: true,
        } if !options.contains(&get(s).as_str()) => {
            custom_field(ui, "Custom (not a preset)", get(s))
        }
        Widget::Custom(Custom::WordRegex(get)) => {
            let pattern = get(s);
            if !is_valid_word_regex(pattern) {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    format!(
                        "Invalid regex {pattern:?}; using default {DEFAULT_WORD_REGEX:?} until fixed."
                    ),
                );
            }
            false
        }
        _ => false,
    }
}

/// Section-specific content below the rows. Returns `true` when the user
/// clicked the manual "Check for updates" button in the Updates section.
fn show_section_footer(
    ui: &mut egui::Ui,
    section: SettingsSection,
    cli_override: bool,
    config: &Config,
    update_status: &UpdateStatusView,
) -> bool {
    match section {
        SettingsSection::Theme => {
            ui.add_space(8.0);
            theme_preview::show_theme_preview(ui, &config.theme.name, cli_override);
            false
        }
        SettingsSection::Updates => show_update_status(ui, update_status),
        _ => false,
    }
}

/// Updater status and the manual check button. `[update] enabled` is a
/// plain row that `ConfigSaver` persists; the button returns `true` on
/// click without mutating `config`, and the panel never touches updater
/// state directly.
fn show_update_status(ui: &mut egui::Ui, status: &UpdateStatusView) -> bool {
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
        text_rect(shapes, text).map(|rect| rect.center())
    }

    fn text_rect(shapes: &[egui::epaint::ClippedShape], text: &str) -> Option<egui::Rect> {
        fn find(shape: &egui::Shape, text: &str) -> Option<egui::Rect> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    Some(t.galley.rect.translate(t.pos.to_vec2()))
                }
                egui::Shape::Vec(v) => v.iter().find_map(|s| find(s, text)),
                _ => None,
            }
        }
        shapes.iter().find_map(|c| find(&c.shape, text))
    }

    #[test]
    fn close_exclusions_can_be_removed_added_and_reset() {
        let mut settings = panel(SettingsSection::Window);
        let mut config = Config::default();
        let ctx = egui::Context::default();
        run_frame(&ctx, &mut settings, &mut config, vec![]);
        let (shapes, _) = run_frame(&ctx, &mut settings, &mut config, vec![]);
        let ssh = text_pos(&shapes, "ssh  ×").expect("default exclusion");
        assert!(click_at(&ctx, &mut settings, &mut config, ssh).changed);
        assert!(
            !config
                .window
                .confirm_close_exclude
                .iter()
                .any(|e| e == "ssh")
        );

        let (shapes, _) = run_frame(&ctx, &mut settings, &mut config, vec![]);
        let field = text_pos(&shapes, "add program").expect("program entry field");
        click_at(&ctx, &mut settings, &mut config, field);
        let (shapes, out) = run_frame(
            &ctx,
            &mut settings,
            &mut config,
            vec![egui::Event::Text("sleep".into())],
        );
        assert!(!out.changed, "drafts aren't saved");
        let add = text_pos(&shapes, "Add").expect("add button");
        assert!(click_at(&ctx, &mut settings, &mut config, add).changed);
        assert_eq!(config.window.confirm_close_exclude.last().unwrap(), "sleep");

        let (shapes, _) = run_frame(&ctx, &mut settings, &mut config, vec![]);
        let reset = text_pos(&shapes, "Reset section").expect("section reset");
        assert!(click_at(&ctx, &mut settings, &mut config, reset).changed);
        assert_eq!(config.window, Config::default().window);
    }

    #[test]
    fn label_selection_stops_at_release_in_the_production_overlay_pass() {
        use crate::renderer::overlay::{overlay_context, run_overlay_pass};
        use egui::{Event, OutputCommand, PointerButton};

        let mut settings = panel(SettingsSection::Updates);
        settings.update_status.version = "1234567890".into();
        let mut config = Config::default();
        let ctx = overlay_context();
        let mut frame = |events| {
            let mut output = run_overlay_pass(&ctx, raw_input(events), |ctx| {
                show_settings(ctx, &mut settings, &mut config);
            });
            let shapes = std::mem::take(&mut output.shapes);
            let copied = output.platform_output.commands.iter().find_map(|cmd| {
                if let OutputCommand::CopyText(text) = cmd {
                    Some(text.clone())
                } else {
                    None
                }
            });
            output.drop_without_applying_deltas();
            (shapes, copied)
        };
        frame(vec![]);
        let (shapes, _) = frame(vec![]);
        let label = text_rect(&shapes, "Current version: 1234567890").unwrap();
        let at = |fraction| egui::pos2(label.left() + label.width() * fraction, label.center().y);
        let button = |pressed, pos| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };

        frame(vec![Event::PointerMoved(at(0.10))]);
        frame(vec![button(true, at(0.10))]);
        frame(vec![Event::PointerMoved(at(0.50))]);
        frame(vec![button(false, at(0.50))]);
        let (_, selected) = frame(vec![Event::Copy]);
        let selected = selected.expect("intentional label drag selects copyable text");
        assert!(!selected.is_empty());

        frame(vec![Event::PointerMoved(at(0.90))]);
        assert_eq!(
            frame(vec![Event::Copy]).1.as_deref(),
            Some(selected.as_str())
        );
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
