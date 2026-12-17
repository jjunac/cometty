//! Settings panel state + validation/diff helpers.
//!
//! `SettingsPanel` is owned by [`crate::app::App`] (App-owned panel state).
//! The egui widgets live in [`crate::renderer::settings_ui`]; everything in
//! this file is headless-testable and must stay free of GPU/window handles.

use std::path::PathBuf;

use winit::keyboard::{Key, ModifiersState};

use crate::config::Config;
use crate::settings_meta::ResetSections;

/// Sidebar sections, generated from [`Config`]'s field order.
pub use crate::config::SettingsSection;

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
    /// `apply_settings_changes` forwards it to `update_settings_changed`.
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
    config.visit_section(section, &mut ResetSections);
}

/// Global reset: the whole file back to compiled defaults.
pub fn reset_all(config: &mut Config) {
    *config = Config::default();
}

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
    fn known_theme_names() {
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
        c.update.check_interval_hours = 24;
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
