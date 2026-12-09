//! Settings panel state + validation/diff helpers.
//!
//! `SettingsPanel` is owned by [`crate::app::App`] (App-owned panel state).
//! The egui widgets live in [`crate::renderer::settings_ui`]; everything in
//! this file is headless-testable and must stay free of GPU/window handles.

use std::path::PathBuf;

use winit::keyboard::{Key, ModifiersState};

use crate::config::Config;

/// Sidebar sections, in display order. Basics are shown inline per section;
/// fine-grained knobs sit under an `Advanced` collapsing header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSection {
    Theme,
    Font,
    Window,
    Terminal,
    Shell,
    Session,
    Cursor,
    Selection,
    Scrollbar,
    Tabbar,
    Panes,
    Input,
    Links,
    Clipboard,
    Logs,
    Updates,
}

impl SettingsSection {
    pub const ALL: [Self; 16] = [
        Self::Theme,
        Self::Font,
        Self::Window,
        Self::Terminal,
        Self::Shell,
        Self::Session,
        Self::Cursor,
        Self::Selection,
        Self::Scrollbar,
        Self::Tabbar,
        Self::Panes,
        Self::Input,
        Self::Links,
        Self::Clipboard,
        Self::Logs,
        Self::Updates,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Theme => "Theme",
            Self::Font => "Font",
            Self::Window => "Window",
            Self::Terminal => "Terminal",
            Self::Shell => "Shell",
            Self::Session => "Session",
            Self::Cursor => "Cursor",
            Self::Selection => "Selection",
            Self::Scrollbar => "Scrollbar",
            Self::Tabbar => "Tab bar",
            Self::Panes => "Panes",
            Self::Input => "Input",
            Self::Links => "Links",
            Self::Clipboard => "Clipboard",
            Self::Logs => "Logs",
            Self::Updates => "Updates",
        }
    }
}

/// Startup context captured in `main` before `App` takes over.
pub struct AppStartup {
    pub config_path_override: Option<PathBuf>,
    pub cli_theme: Option<String>,
    pub config_corrupt: bool,
}

/// In-app settings overlay state.
pub struct SettingsPanel {
    pub open: bool,
    pub section: SettingsSection,
    pub cli_theme_override: Option<String>,
    pub custom_config_path: Option<PathBuf>,
    pub corrupt_at_startup: bool,
    pub last_error: Option<String>,
    /// Transient inline hint (e.g. "font size reset to default").
    /// Set on clamp/repair, cleared on section switch or close.
    pub notice: Option<String>,
    pub history_usage: Option<(usize, usize, u64)>,
    /// Read-only updater status for the Updates section. The App refreshes
    /// it whenever controller state changes; the panel never reads the
    /// controller directly.
    pub update_status: UpdateStatusView,
}

/// Availability of the manual "Check for updates" button in Settings → Updates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckButtonState {
    /// Button is clickable and starts an immediate check job.
    Enabled,
    /// A check, download, verification, or install job is already in flight.
    Busy,
    /// A validated update bundle is already staged and waiting for restart.
    Staged,
    /// This build's version is not plain `X.Y.Z` (inert updater).
    #[default]
    Unavailable,
}

/// Plain snapshot of updater state shown in the Updates section.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateStatusView {
    /// Running version, e.g. "0.4.0".
    pub version: String,
    /// What the updater does in this launch mode (e.g. why it only notifies).
    pub mode: String,
    /// Outcome of the most recent check, if any ran this session.
    pub last_outcome: Option<String>,
    /// Whether the manual "Check for updates" button is clickable or why not.
    pub check_button: CheckButtonState,
}

impl SettingsPanel {
    pub fn new(startup: AppStartup) -> Self {
        Self {
            open: false,
            section: SettingsSection::Theme,
            cli_theme_override: startup.cli_theme,
            custom_config_path: startup.config_path_override,
            corrupt_at_startup: startup.config_corrupt,
            last_error: None,
            notice: None,
            history_usage: None,
            update_status: UpdateStatusView::default(),
        }
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.notice = None;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.notice = None;
    }

    /// Session-only override notice (`defaults < file < CLI flags`).
    /// While set, theme edits persist to the file but don't fight the live
    /// session until relaunch without the flag.
    pub fn cli_banner(&self) -> Option<String> {
        self.cli_theme_override.as_ref().map(|t| {
            format!("CLI override active: --theme {t} (session only; file edits apply on relaunch)")
        })
    }

    /// Where auto-save writes: `--config PATH` when given, else the default.
    pub fn effective_save_path(&self) -> Option<PathBuf> {
        if let Some(p) = self.custom_config_path.clone() {
            return Some(p);
        }
        Config::default_path()
    }

    /// Human-readable save target for the panel footer.
    pub fn config_path_label(&self) -> String {
        match self.effective_save_path() {
            Some(p) => p.display().to_string(),
            None => "<no HOME; cannot save>".to_string(),
        }
    }

    pub fn report_saved(&mut self) {
        self.last_error = None;
    }

    pub fn report_error(&mut self, err: impl std::fmt::Display) {
        self.last_error = Some(err.to_string());
    }
}

/// Live-apply routing: which subsystems a config change touches.
/// Shell/cwd/term are deliberately absent — they only affect new tabs.
#[derive(Debug, Default)]
pub struct ApplyActions {
    pub theme: bool,
    pub font: bool,
    pub window_size: bool,
    pub terminal: bool,
    pub chrome: bool,
    /// `[panes]` changed: divider width resizes every pane; the rest only
    /// needs a repaint. Not part of `chrome` (no renderer reconfiguration).
    pub panes: bool,
    pub log: bool,
    /// `[update]` changed. Deliberately not part of `chrome`: an update-only
    /// edit must not reach `Renderer::apply_config` (keeps shaping caches).
    /// `apply_settings_changes` forwards it to `update_enabled_changed`.
    pub update: bool,
    pub any: bool,
}

/// Diff two `Config` snapshots into [`ApplyActions`].
pub fn diff_actions(old: &Config, new: &Config) -> ApplyActions {
    let theme = old.theme != new.theme;
    let font = old.font != new.font;
    let window_size =
        old.window.width != new.window.width || old.window.height != new.window.height;
    let terminal = old.terminal != new.terminal;
    let chrome = old.scrollbar != new.scrollbar
        || old.tabbar != new.tabbar
        || old.cursor != new.cursor
        || old.selection != new.selection
        || old.input != new.input
        || old.links != new.links
        || old.clipboard != new.clipboard;
    let panes = old.panes != new.panes;
    let log = old.log != new.log;
    let update = old.update != new.update;
    let any = old != new;
    ApplyActions {
        theme,
        font,
        window_size,
        terminal,
        chrome,
        panes,
        log,
        update,
        any,
    }
}

/// Reset one sidebar section to compiled defaults.
pub fn reset_section(config: &mut Config, section: SettingsSection) {
    let defaults = Config::default();
    match section {
        SettingsSection::Theme => config.theme = defaults.theme,
        SettingsSection::Font => config.font = defaults.font,
        SettingsSection::Window => config.window = defaults.window,
        SettingsSection::Terminal => config.terminal = defaults.terminal,
        SettingsSection::Shell => config.shell = defaults.shell,
        SettingsSection::Session => config.session = defaults.session,
        SettingsSection::Cursor => config.cursor = defaults.cursor,
        SettingsSection::Selection => config.selection = defaults.selection,
        SettingsSection::Scrollbar => config.scrollbar = defaults.scrollbar,
        SettingsSection::Tabbar => config.tabbar = defaults.tabbar,
        SettingsSection::Panes => config.panes = defaults.panes,
        SettingsSection::Input => config.input = defaults.input,
        SettingsSection::Links => config.links = defaults.links,
        SettingsSection::Clipboard => config.clipboard = defaults.clipboard,
        SettingsSection::Logs => config.log = defaults.log,
        SettingsSection::Updates => config.update = defaults.update,
    }
}

/// Global reset: the whole file back to compiled defaults.
pub fn reset_all(config: &mut Config) {
    *config = Config::default();
}

pub const FONT_FAMILIES: [&str; 5] = ["monospace", "sans", "serif", "cursive", "fantasy"];
pub const CURSOR_SHAPES: [&str; 3] = ["block", "underline", "bar"];
/// Values offered for `[links] open_modifier` (in picker order).
pub const LINK_MODIFIERS: [&str; 5] = ["auto", "cmd", "ctrl", "alt", "none"];
/// Values offered for `[links] underline`.
pub const LINK_UNDERLINES: [&str; 3] = ["always", "hover", "never"];
/// Values offered for `[session] restore`, paired with their Settings
/// descriptions (in picker order).
pub const SESSION_RESTORE_MODES: [(&str, &str); 3] = [
    (
        "scrollback",
        "Reopens tabs, split panes, working directories, window size and position, plus each pane's history and screen.",
    ),
    (
        "tabs",
        "Reopens tabs, split panes, working directories, and window size and position with fresh screens.",
    ),
    (
        "off",
        "Starts fresh on launch and clears any saved session.",
    ),
];
/// Values offered for `[clipboard] osc52` (least to most permissive).
pub const OSC52_MODES: [&str; 3] = ["off", "write", "read-write"];
/// Values offered for `[tabbar] attention` (most to least visible).
pub const ATTENTION_MODES: [&str; 3] = ["pulse", "static", "off"];
/// Values offered for `[log] level` (least to most verbose). Parsing is
/// `log`'s own, so these names are just the picker's list.
pub const LOG_LEVELS: [&str; 6] = ["off", "error", "warn", "info", "debug", "trace"];

pub fn is_known_theme(name: &str) -> bool {
    crate::theme::Theme::all().iter().any(|t| t.name == name)
}

/// `Ctrl+,` / `Cmd+,` toggles the panel. Shift is allowed (some layouts
/// report `<` for Shift+comma); Alt is not.
pub fn is_settings_toggle(logical_key: &Key, modifiers: &ModifiersState) -> bool {
    let Key::Character(s) = logical_key else {
        return false;
    };
    if s.as_str() != "," && s.as_str() != "<" {
        return false;
    }
    if modifiers.alt_key() {
        return false;
    }
    let ctrl = modifiers.control_key() && !modifiers.super_key();
    let sup = modifiers.super_key() && !modifiers.control_key();
    ctrl != sup
}

/// Clamp a positive float, falling back to the compiled default.
/// Returns `(value, was_repaired)` so the UI can show an inline hint.
pub fn repair_positive_f32(value: f32, fallback: f32) -> (f32, bool) {
    if value.is_finite() && value > 0.0 {
        (value, false)
    } else {
        (fallback, true)
    }
}

/// Keep any finite float (zero allowed), else `fallback`.
/// Returns `(value, was_repaired)`.
pub fn repair_finite_f32(value: f32, fallback: f32) -> (f32, bool) {
    if value.is_finite() {
        (value, false)
    } else {
        (fallback, true)
    }
}

/// Clamp a positive double, falling back to the compiled default.
/// Returns `(value, was_repaired)`.
pub fn repair_positive_f64(value: f64, fallback: f64) -> (f64, bool) {
    if value.is_finite() && value > 0.0 {
        (value, false)
    } else {
        (fallback, true)
    }
}

/// Clamp a `usize` below `min` back to `fallback`.
/// Returns `(value, was_repaired)`.
pub fn repair_min_usize(value: usize, min: usize, fallback: usize) -> (usize, bool) {
    if value >= min {
        (value, false)
    } else {
        (fallback, true)
    }
}

/// Clamp a `u32` below `min` back to `fallback`.
/// Returns `(value, was_repaired)`.
pub fn repair_min_u32(value: u32, min: u32, fallback: u32) -> (u32, bool) {
    if value >= min {
        (value, false)
    } else {
        (fallback, true)
    }
}

/// Clamp a `u64` below `min` back to `fallback`.
/// Returns `(value, was_repaired)`.
pub fn repair_min_u64(value: u64, min: u64, fallback: u64) -> (u64, bool) {
    if value >= min {
        (value, false)
    } else {
        (fallback, true)
    }
}

/// Repair a min/max pair (`0` = degenerate, inverted = swapped).
/// Returns `(min, max, was_repaired)`.
pub fn normalize_min_max(
    min: usize,
    max: usize,
    default_min: usize,
    default_max: usize,
) -> (usize, usize, bool) {
    let mut repaired = false;
    let mut min = if min == 0 {
        repaired = true;
        default_min
    } else {
        min
    };
    let mut max = if max == 0 {
        repaired = true;
        default_max
    } else {
        max
    };
    if min > max {
        std::mem::swap(&mut min, &mut max);
        repaired = true;
    }
    (min, max, repaired)
}

/// Keep the first alphanumeric char of a shortcut label, else `fallback`.
pub fn sanitize_key_label(raw: &str, fallback: &str) -> String {
    if let Some(ch) = raw.chars().find(|c| c.is_ascii_alphanumeric()) {
        ch.to_ascii_lowercase().to_string()
    } else {
        fallback.to_string()
    }
}

/// Accept only `block | underline | bar` (case-insensitive).
/// Returns `(shape, was_repaired)`.
pub fn sanitize_cursor_shape(raw: &str) -> (String, bool) {
    let lower = raw.trim().to_ascii_lowercase();
    if CURSOR_SHAPES.contains(&lower.as_str()) {
        (lower, false)
    } else {
        ("block".to_string(), true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::ModifiersState;

    #[test]
    fn toggle_shortcut() {
        let comma: Key = Key::Character(",".into());
        let lt: Key = Key::Character("<".into());
        let c: Key = Key::Character("c".into());
        assert!(is_settings_toggle(&comma, &ModifiersState::CONTROL));
        assert!(is_settings_toggle(&comma, &ModifiersState::SUPER));
        assert!(is_settings_toggle(&lt, &ModifiersState::CONTROL));
        assert!(!is_settings_toggle(&c, &ModifiersState::CONTROL));
        assert!(!is_settings_toggle(&comma, &ModifiersState::empty()));
        assert!(!is_settings_toggle(
            &comma,
            &(ModifiersState::CONTROL | ModifiersState::ALT)
        ));
        assert!(!is_settings_toggle(
            &comma,
            &(ModifiersState::CONTROL | ModifiersState::SUPER)
        ));
    }

    #[test]
    fn repair_helpers() {
        assert_eq!(repair_positive_f32(14.0, 14.0), (14.0, false));
        assert_eq!(repair_positive_f32(0.0, 14.0), (14.0, true));
        assert_eq!(repair_positive_f32(f32::NAN, 14.0), (14.0, true));
        assert_eq!(repair_positive_f32(f32::INFINITY, 14.0), (14.0, true));
        assert_eq!(repair_finite_f32(0.0, 2.0), (0.0, false));
        assert_eq!(repair_finite_f32(f32::NAN, 2.0), (2.0, true));
        assert_eq!(repair_positive_f64(7.0, 7.0), (7.0, false));
        assert_eq!(repair_positive_f64(0.0, 7.0), (7.0, true));
        assert_eq!(repair_min_usize(5, 1, 8), (5, false));
        assert_eq!(repair_min_usize(0, 1, 8), (8, true));
        assert_eq!(repair_min_u32(800, 1, 800), (800, false));
        assert_eq!(repair_min_u32(0, 1, 800), (800, true));
        assert_eq!(repair_min_u64(530, 1, 530), (530, false));
        assert_eq!(repair_min_u64(0, 1, 530), (530, true));
        assert_eq!(normalize_min_max(1, 1024, 1, 1024), (1, 1024, false));
        assert_eq!(normalize_min_max(0, 0, 1, 1024), (1, 1024, true));
        assert_eq!(normalize_min_max(9999, 10, 1, 1024), (10, 9999, true));
    }

    #[test]
    fn sanitize_helpers() {
        assert_eq!(sanitize_key_label("C", "c"), "c");
        assert_eq!(sanitize_key_label("", "c"), "c");
        assert_eq!(sanitize_key_label(",,t", "c"), "t");
        assert_eq!(sanitize_cursor_shape("Bar"), ("bar".to_string(), false));
        assert_eq!(sanitize_cursor_shape("beam"), ("block".to_string(), true));
        assert!(is_known_theme("vscode"));
        assert!(!is_known_theme("nope"));
    }

    #[test]
    fn diff_routes_sections() {
        let old = Config::default();
        let mut new = old.clone();
        assert!(!diff_actions(&old, &new).any);
        new.font.size = 18.0;
        let a = diff_actions(&old, &new);
        assert!(a.font && a.any);
        assert!(!a.theme && !a.terminal && !a.window_size && !a.chrome);
        new = old.clone();
        new.theme.name = "vscode".to_string();
        assert!(diff_actions(&old, &new).theme);
        new = old.clone();
        new.theme.bold_is_bright = false;
        let a = diff_actions(&old, &new);
        assert!(a.theme && a.any);
        assert!(!a.font && !a.terminal && !a.window_size && !a.chrome && !a.log);
        new = old.clone();
        new.window.width = 1024;
        assert!(diff_actions(&old, &new).window_size);
        new = old.clone();
        new.window.confirm_close = "never".to_string();
        let a = diff_actions(&old, &new);
        assert!(a.any, "confirm_close saves without flushing caches");
        assert!(
            !a.window_size
                && !a.chrome
                && !a.terminal
                && !a.theme
                && !a.font
                && !a.log
                && !a.update
        );
        new = old.clone();
        new.terminal.scrollback_lines = 100;
        assert!(diff_actions(&old, &new).terminal);
        new = old.clone();
        new.shell.shell = "/bin/zsh".to_string();
        let a = diff_actions(&old, &new);
        assert!(a.any);
        assert!(!a.theme && !a.font && !a.terminal && !a.chrome && !a.window_size);
        new = old.clone();
        new.tabbar.height = 48.0;
        assert!(diff_actions(&old, &new).chrome);
        new = old.clone();
        new.tabbar.hover_tooltip = false;
        let a = diff_actions(&old, &new);
        assert!(a.chrome && a.any && !a.font && !a.theme && !a.terminal);
        new = old.clone();
        new.log.level = "trace".to_string();
        let a = diff_actions(&old, &new);
        assert!(a.log && a.any);
        assert!(!a.chrome && !a.font && !a.theme);
        new = old.clone();
        new.links.underline = "always".to_string();
        assert!(diff_actions(&old, &new).chrome);
        new = old.clone();
        new.links.open_files = false;
        assert!(diff_actions(&old, &new).chrome);
        new = old.clone();
        new.links.file_opener = "code -g {path}:{line}:{col}".to_string();
        assert!(diff_actions(&old, &new).chrome);
        new = old.clone();
        new.clipboard.osc52 = "read-write".to_string();
        assert!(diff_actions(&old, &new).chrome);
        new = old.clone();
        new.session.restore = "off".to_string();
        let a = diff_actions(&old, &new);
        assert!(a.any, "saved, but nothing to live-apply");
        assert!(!a.chrome && !a.terminal && !a.theme && !a.font && !a.window_size);
    }

    #[test]
    fn resets_restore_defaults() {
        let mut c = Config::default();
        c.font.size = 24.0;
        c.theme.name = "vscode".to_string();
        c.theme.bold_is_bright = false;
        reset_section(&mut c, SettingsSection::Font);
        assert_eq!(c.font.size, 14.0);
        assert_eq!(c.theme.name, "vscode");
        assert!(!c.theme.bold_is_bright);
        reset_section(&mut c, SettingsSection::Theme);
        assert_eq!(c.theme, Config::default().theme);
        c.font.size = 24.0;
        reset_all(&mut c);
        assert_eq!(c, Config::default());
    }

    #[test]
    fn updates_section_listed_and_resets() {
        assert_eq!(SettingsSection::ALL.len(), 16);
        assert!(SettingsSection::ALL.contains(&SettingsSection::Updates));
        assert_eq!(SettingsSection::Updates.title(), "Updates");
        let mut c = Config::default();
        c.update.enabled = false;
        c.font.size = 24.0;
        reset_section(&mut c, SettingsSection::Updates);
        assert_eq!(c.update, Config::default().update);
        assert_eq!(c.font.size, 24.0, "other sections untouched");
    }

    #[test]
    fn a_panes_edit_routes_only_to_panes() {
        let old = Config::default();
        let mut new = old.clone();
        new.panes.inactive_dim = 0.5;
        let a = diff_actions(&old, &new);
        assert!(a.panes && a.any);
        assert!(!a.chrome && !a.font && !a.theme && !a.terminal && !a.window_size && !a.log);
    }

    /// An update-only edit routes only to `update`, never `chrome`,
    /// so the renderer (and its shaping caches) is left alone.
    #[test]
    fn update_only_diff_sets_update_and_nothing_else() {
        let old = Config::default();
        let mut new = old.clone();
        new.update.enabled = !old.update.enabled;
        let a = diff_actions(&old, &new);
        assert!(a.update && a.any);
        assert!(!a.theme && !a.font && !a.window_size && !a.terminal && !a.chrome && !a.log);
        let mut other = old.clone();
        other.tabbar.height = 48.0;
        assert!(!diff_actions(&old, &other).update);
    }

    #[test]
    fn banner_and_path_label() {
        let p = SettingsPanel::new(AppStartup {
            config_path_override: None,
            cli_theme: Some("vscode".to_string()),
            config_corrupt: false,
        });
        assert!(p.cli_banner().unwrap().contains("--theme vscode"));
        assert!(p.config_path_label().contains("cometty"));
        let q = SettingsPanel::new(AppStartup {
            config_path_override: Some(PathBuf::from("/tmp/x.toml")),
            cli_theme: None,
            config_corrupt: false,
        });
        assert!(q.cli_banner().is_none());
        assert_eq!(q.config_path_label(), "/tmp/x.toml");
    }
}
