//! Hyperlink hints + click-to-open (view side).

use winit::keyboard::ModifiersState;
use winit::window::CursorIcon;

use super::App;
use crate::config::LinksConfig;
use crate::links::{HintView, LinkContext, LinkTarget, OpenError, OpenOutcome};

/// True when the configured "open link" modifier is held. `auto` means Cmd
/// on macOS and Ctrl elsewhere; `none` disables hints and click-to-open.
pub fn hint_modifier_held(modifiers: &ModifiersState, config: &LinksConfig) -> bool {
    match config.open_modifier.as_str() {
        "cmd" => modifiers.super_key() && !modifiers.control_key(),
        "ctrl" => modifiers.control_key() && !modifiers.super_key(),
        "alt" => modifiers.alt_key() && !modifiers.control_key(),
        "none" => false,
        _ => {
            if cfg!(target_os = "macos") {
                modifiers.super_key()
            } else {
                modifiers.control_key()
            }
        }
    }
}

impl App {
    /// Hint modifier currently held (opens links on click).
    pub(crate) fn hints_active(&self) -> bool {
        hint_modifier_held(&self.modifiers, &self.config.links)
    }

    /// Link underlines should be painted this frame: `always`, `never`, or
    /// only while the modifier is held (`hover`, the default).
    fn hints_visible(&self) -> bool {
        match self.config.links.underline.as_str() {
            "always" => true,
            "never" => false,
            _ => self.hints_active(),
        }
    }

    /// View-space link runs for this frame, or `None` when underlines are
    /// off. Cached per tab against the grid view version, link settings,
    /// working directory, and modifier-press generation.
    pub(crate) fn link_hint_view(&mut self) -> Option<HintView> {
        if !self.hints_visible() {
            return None;
        }
        let tab = self.tabs.get_mut(self.active)?;
        Some(
            tab.link_hints(
                &self.config.links,
                self.link_hint_generation,
                self.home_dir.as_deref(),
                self.local_host.as_deref(),
            )
            .clone(),
        )
    }

    /// Link or local path under the cursor while the hint modifier is held:
    /// an `OSC 8` hyperlink wins, then a detected plain-text URL or local path.
    pub(crate) fn link_under_cursor(&self) -> Option<LinkTarget> {
        if !self.hints_active() {
            return None;
        }
        let (col, view_row) = self.cell_under_cursor()?;
        self.link_at_cell(col, view_row)
    }

    /// Resolve a link at visible `(col, view_row)` on the active tab (pure seam
    /// testable without a window/renderer).
    pub(crate) fn link_at_cell(&self, col: usize, view_row: usize) -> Option<LinkTarget> {
        let tab = self.active_tab()?;
        let grid = tab.terminal.grid();
        let global = self.view_to_global(view_row)?;
        let local_host = self.local_host.as_deref();
        let ctx = LinkContext {
            detect_urls: self.config.links.detect_urls,
            open_files: self.config.links.open_files,
            detect_paths: self.config.links.detect_paths,
            cwd: tab.local_cwd(local_host),
            home: self.home_dir.as_deref(),
            local_host,
            platform: crate::links::platform(),
        };
        if let Some(id) = grid.hyperlink_id_at(global, col) {
            let uri = grid.hyperlink_uri(id)?;
            let target = crate::links::resolve_osc8_uri(uri, &ctx);
            if target.is_none() {
                log::debug!("ignoring unopenable OSC 8 link {uri:?}");
            }
            return target;
        }
        crate::links::detected_link_at_in_grid(grid, global, col, &ctx)
    }

    /// Open the link or local path under the cursor (if any) and report
    /// whether the press was consumed. Rejected targets are ignored quietly
    /// (debug log).
    pub(crate) fn open_link_at_cursor(&mut self) -> bool {
        let Some(target) = self.link_under_cursor() else {
            return false;
        };
        match crate::links::open_target(&target, &self.config.links) {
            Ok(OpenOutcome::Opened(pid)) => log::info!("opened link {target:?} (pid {pid})"),
            Ok(OpenOutcome::Revealed(pid)) => {
                log::info!("revealed executable/bundle path {target:?} (pid {pid})")
            }
            Err(OpenError::Rejected) => log::debug!("refusing to open link {target:?}"),
            Err(OpenError::NotFound) => log::debug!("local path no longer exists: {target:?}"),
            Err(OpenError::Spawn(e)) => log::warn!("failed to open link {target:?}: {e}"),
        }
        true
    }

    /// Pointer cursor over a clickable link or a marked prompt indicator in
    /// the left gutter; default everywhere else. Cheap no-op while unchanged.
    pub(crate) fn update_link_cursor(&mut self) {
        let gutter_pointer = matches!(
            self.chrome_hover,
            super::mouse::ChromeHover::PromptGutter(_)
        ) && !self.tab_drag.captures_pointer()
            && !self.cursor_over_tab_menu();
        let cell = (!gutter_pointer
            && self.hints_active()
            && !self.tab_drag.captures_pointer()
            && !self.cursor_over_tab_menu())
        .then(|| self.cell_under_cursor())
        .flatten();
        let link_pointer = cell.is_some_and(|(col, row)| {
            let generation = self.link_hint_generation;
            let config = &self.config.links;
            let home = self.home_dir.as_deref();
            let local_host = self.local_host.as_deref();
            self.tabs.get_mut(self.active).is_some_and(|tab| {
                tab.link_hints(config, generation, home, local_host)
                    .hit(row, col, 1)
            })
        });
        // A divider (hovered or held) shows its resize cursor.
        let resize = match (self.pane_drag, self.chrome_hover) {
            (Some(drag), _) => Some(drag.axis),
            (None, super::mouse::ChromeHover::Divider(axis)) => Some(axis),
            _ => None,
        };
        let desired = match resize {
            Some(crate::panes::Axis::Columns) => CursorIcon::ColResize,
            Some(crate::panes::Axis::Rows) => CursorIcon::RowResize,
            None if gutter_pointer || link_pointer => CursorIcon::Pointer,
            None => CursorIcon::Default,
        };
        self.set_link_cursor_icon(desired);
    }

    /// Push a cursor icon to the window when it changed.
    pub(crate) fn set_link_cursor_icon(&mut self, desired: CursorIcon) {
        if self.cursor_icon == desired {
            return;
        }
        self.cursor_icon = desired;
        if let Some(w) = self.window.as_ref() {
            w.set_cursor(desired);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LinksConfig;

    fn cfg(mode: &str) -> LinksConfig {
        LinksConfig {
            open_modifier: mode.to_string(),
            ..LinksConfig::default()
        }
    }

    #[test]
    fn modifier_matching_per_mode() {
        let cmd = ModifiersState::SUPER;
        let ctrl = ModifiersState::CONTROL;
        let alt = ModifiersState::ALT;
        assert!(hint_modifier_held(&cmd, &cfg("cmd")));
        assert!(!hint_modifier_held(&ctrl, &cfg("cmd")));
        assert!(hint_modifier_held(&ctrl, &cfg("ctrl")));
        assert!(!hint_modifier_held(&cmd, &cfg("ctrl")));
        assert!(hint_modifier_held(&alt, &cfg("alt")));
        // Ctrl+Alt is a text-composition combo, not a link modifier.
        assert!(!hint_modifier_held(
            &(ModifiersState::CONTROL | ModifiersState::ALT),
            &cfg("alt")
        ));
        assert!(!hint_modifier_held(&ModifiersState::empty(), &cfg("auto")));
        assert!(!hint_modifier_held(&cmd, &cfg("none")));
        assert!(!hint_modifier_held(&ctrl, &cfg("none")));
        // `auto` follows the platform.
        if cfg!(target_os = "macos") {
            assert!(hint_modifier_held(&cmd, &cfg("auto")));
            assert!(!hint_modifier_held(&ctrl, &cfg("auto")));
        } else {
            assert!(hint_modifier_held(&ctrl, &cfg("auto")));
            assert!(!hint_modifier_held(&cmd, &cfg("auto")));
        }
    }

    #[test]
    fn app_resolves_multiline_wrapped_link_on_every_row() {
        let mut config = crate::config::Config::default();
        config.links.open_modifier = "ctrl".to_string();
        let mut app = App::new(
            None,
            crate::theme::Theme::default(),
            config,
            crate::app::AppStartup {
                config_path_override: None,
                cli_theme: None,
                config_corrupt: false,
            },
            std::sync::Arc::new(std::sync::Mutex::new(crate::logbuf::LogBuffer::new(10))),
        );
        let (pty, _, _) = crate::pty::test_support::session();
        let mut terminal = crate::term::Terminal::new(20, 4, crate::theme::Theme::default());
        terminal.feed(b"see https://example.com/very/long/wrapped/path done");
        app.tabs.push(crate::app::Tab::new(1, terminal, pty));
        app.modifiers = ModifiersState::CONTROL;
        assert!(app.hints_active());

        let expected = Some(LinkTarget::Url(
            "https://example.com/very/long/wrapped/path".to_string(),
        ));
        // Row 0: `see https://example.` (cols 4..=19)
        assert_eq!(app.link_at_cell(5, 0), expected);
        // Row 1: `com/very/long/wrappe` (cols 0..=19)
        assert_eq!(app.link_at_cell(0, 1), expected);
        assert_eq!(app.link_at_cell(15, 1), expected);
        // Row 2: `d/path done` (cols 0..=5)
        assert_eq!(app.link_at_cell(3, 2), expected);
        assert_eq!(app.link_at_cell(8, 2), None);

        // HintView matches every clickable cell.
        let hints = app.link_hint_view().expect("hints visible under ctrl");
        assert!(hints.hit(0, 5, 1));
        assert!(hints.hit(1, 0, 1));
        assert!(hints.hit(2, 3, 1));
        assert!(!hints.hit(2, 8, 1));
    }
}
