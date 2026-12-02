//! Platform-independent application menu model, state derivation, and action
//! dispatch.
//!
//! The macOS native menu bar (`crate::menu`) is a thin `muda` adapter over
//! [`MenuAction`], [`MenuShortcuts`], and [`MenuState`]. Keeping policy,
//! shortcut resolution, enablement, and dispatch here makes every rule
//! headless-testable without a display, GPU, or AppKit main thread.

use crate::app::settings::{CheckButtonState, SettingsSection};
use crate::config::InputConfig;
use crate::links::OpenError;
use crate::renderer::update_ui::UpdateAction;
use crate::selection::{CellPos, SelectMode, Selection};

use super::App;

pub(crate) const DOCS_URL: &str = "https://github.com/jjunac/cometty/blob/main/docs/usage.md";
pub(crate) const RELEASES_URL: &str = "https://github.com/jjunac/cometty/releases";
pub(crate) const ISSUES_URL: &str = "https://github.com/jjunac/cometty/issues/new";

/// Every app-handled menu bar command. Predefined OS commands (About, Services,
/// Hide, Minimize, Zoom, Full Screen, Bring All to Front) are dispatched
/// directly by AppKit and do not pass through this enum; `Quit` is custom so
/// `Cmd+Q` routes through the close-confirmation and key-repeat guards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) enum MenuAction {
    CheckForUpdates,
    OpenSettings,
    Quit,
    NewTab,
    DuplicateTab,
    ToggleBackgroundTab,
    TogglePeekBackground,
    CloseTab,
    SplitRight,
    SplitDown,
    TogglePaneZoom,
    EqualizePanes,
    CloseOtherTabs,
    CloseTabsToRight,
    CloseWindow,
    Cut,
    Copy,
    Paste,
    SelectAll,
    SelectCommandOutput,
    CopyCommandOutput,
    CopyPath,
    Find,
    FindNext,
    FindPrevious,
    ClearScrollback,
    SelectTheme(&'static str),
    ZoomIn,
    ZoomOut,
    ZoomReset,
    PreviousPrompt,
    NextPrompt,
    ScrollToTop,
    ScrollToBottom,
    PreviousTab,
    NextTab,
    MoveTabLeft,
    MoveTabRight,
    OpenLogs,
    OpenWhatsNew,
    OpenDocs,
    OpenReleases,
    ReportIssue,
}

/// Result of dispatching a menu action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) enum MenuOutcome {
    Continue,
    /// Exit the event loop through `ApplicationHandler::exiting()` (saving the
    /// session like a normal window close / quit).
    Exit,
}

/// Key component of a macOS menu accelerator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) enum MenuKey {
    Char(char),
    ArrowUp,
    ArrowDown,
    Enter,
}

/// A `Cmd` (Super) menu accelerator, optionally with `Shift`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct MenuShortcut {
    pub(crate) shift: bool,
    pub(crate) key: MenuKey,
}

impl MenuShortcut {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) const fn char(shift: bool, key: char) -> Self {
        Self {
            shift,
            key: MenuKey::Char(key),
        }
    }
}

/// Resolved macOS menu bar accelerators derived from [`InputConfig`].
///
/// Reserved macOS/app combos (`⌘H`, `⌘Q`, `⌘M`, `⌘,`, `⇧⌘L`) are never
/// shadowed; user-configured `[input]` shortcuts come next, and fixed secondary
/// menu shortcuts (`⇧⌘W`, `⌘X`, `⌘A`, `⇧⌘A`, `⇧⌘C`, `⌘G`, `⇧⌘G`, `⌘K`, `⌘+`,
/// `⌘-`, `⌘0`, `⌘↑`, `⌘↓`) claim their slots only when unused so duplicate menu
/// equivalents can never occur.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct MenuShortcuts {
    pub(crate) new_tab: Option<MenuShortcut>,
    pub(crate) close_tab: Option<MenuShortcut>,
    pub(crate) split_right: Option<MenuShortcut>,
    pub(crate) split_down: Option<MenuShortcut>,
    pub(crate) zoom_pane: Option<MenuShortcut>,
    pub(crate) equalize_panes: Option<MenuShortcut>,
    pub(crate) close_window: Option<MenuShortcut>,
    pub(crate) toggle_background: Option<MenuShortcut>,
    pub(crate) peek_background: Option<MenuShortcut>,
    pub(crate) cut: Option<MenuShortcut>,
    pub(crate) copy: Option<MenuShortcut>,
    pub(crate) paste: Option<MenuShortcut>,
    pub(crate) select_all: Option<MenuShortcut>,
    pub(crate) select_command_output: Option<MenuShortcut>,
    pub(crate) copy_command_output: Option<MenuShortcut>,
    pub(crate) find: Option<MenuShortcut>,
    pub(crate) find_next: Option<MenuShortcut>,
    pub(crate) find_prev: Option<MenuShortcut>,
    pub(crate) clear_scrollback: Option<MenuShortcut>,
    pub(crate) zoom_in: Option<MenuShortcut>,
    pub(crate) zoom_out: Option<MenuShortcut>,
    pub(crate) zoom_reset: Option<MenuShortcut>,
    pub(crate) prev_prompt: Option<MenuShortcut>,
    pub(crate) next_prompt: Option<MenuShortcut>,
}

impl MenuShortcuts {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn from_input(input: &InputConfig) -> Self {
        let mut used = vec![
            // Fixed OS / top-level app menu accelerators (Cmd-only / Shift+Cmd).
            MenuShortcut::char(false, 'h'),
            MenuShortcut::char(false, 'q'),
            MenuShortcut::char(false, 'm'),
            MenuShortcut::char(false, ','),
            MenuShortcut::char(true, 'l'),
        ];
        // User-configurable [input] shortcuts take priority over secondary
        // defaults so remapping e.g. `new_tab_key = "k"` never collides.
        let new_tab = claim(&mut used, input.new_tab_super, false, &input.new_tab_key);
        let close_tab = claim(
            &mut used,
            input.close_tab_super,
            false,
            &input.close_tab_key,
        );
        let split_right = claim(&mut used, input.panes_super, false, &input.split_key);
        let split_down = claim(&mut used, input.panes_super, true, &input.split_key);
        let zoom_pane = claim_key(&mut used, input.panes_super, true, MenuKey::Enter);
        let equalize_panes = claim(&mut used, input.panes_super, true, "e");
        let toggle_background = claim(
            &mut used,
            input.background_super,
            false,
            &input.background_key,
        );
        let peek_background = claim(
            &mut used,
            input.peek_super_shift,
            true,
            &input.background_key,
        );
        let copy = claim(&mut used, input.copy_super, false, &input.copy_key);
        let paste = claim(&mut used, input.paste_super, false, &input.paste_key);
        let find = claim(&mut used, input.search_super, false, &input.search_key);

        let close_window = claim(&mut used, true, true, "w");
        let cut = claim(&mut used, true, false, "x");
        let select_all = claim(&mut used, true, false, "a");
        let select_command_output = claim(&mut used, true, true, "a");
        let copy_command_output = claim(&mut used, true, true, "c");
        let find_next = claim(&mut used, true, false, "g");
        let find_prev = claim(&mut used, true, true, "g");
        let clear_scrollback = claim(&mut used, true, false, "k");
        let zoom_in = claim_fixed(&mut used, input.zoom_super, false, '+');
        let zoom_out = claim_fixed(&mut used, input.zoom_super, false, '-');
        let zoom_reset = claim(&mut used, input.zoom_super, false, "0");
        let prev_prompt = claim_key(&mut used, input.prompt_jump_super, false, MenuKey::ArrowUp);
        let next_prompt = claim_key(
            &mut used,
            input.prompt_jump_super,
            false,
            MenuKey::ArrowDown,
        );

        Self {
            new_tab,
            close_tab,
            split_right,
            split_down,
            zoom_pane,
            equalize_panes,
            close_window,
            toggle_background,
            peek_background,
            cut,
            copy,
            paste,
            select_all,
            select_command_output,
            copy_command_output,
            find,
            find_next,
            find_prev,
            clear_scrollback,
            zoom_in,
            zoom_out,
            zoom_reset,
            prev_prompt,
            next_prompt,
        }
    }
}

fn single_shortcut_char(raw: &str) -> Option<char> {
    let mut chars = raw.trim().chars();
    let ch = chars.next()?;
    if chars.next().is_some() || !ch.is_ascii_alphanumeric() {
        return None;
    }
    Some(ch.to_ascii_lowercase())
}

fn claim_key(
    used: &mut Vec<MenuShortcut>,
    enabled: bool,
    shift: bool,
    key: MenuKey,
) -> Option<MenuShortcut> {
    if !enabled {
        return None;
    }
    let shortcut = MenuShortcut { shift, key };
    if used.contains(&shortcut) {
        return None;
    }
    used.push(shortcut);
    Some(shortcut)
}

fn claim_fixed(
    used: &mut Vec<MenuShortcut>,
    enabled: bool,
    shift: bool,
    key: char,
) -> Option<MenuShortcut> {
    claim_key(used, enabled, shift, MenuKey::Char(key))
}

fn claim(
    used: &mut Vec<MenuShortcut>,
    enabled: bool,
    shift: bool,
    raw_key: &str,
) -> Option<MenuShortcut> {
    if !enabled {
        return None;
    }
    let key = single_shortcut_char(raw_key)?;
    claim_fixed(used, true, shift, key)
}

/// Snapshot of every dynamic menu item property (enablement, titles, active
/// theme). Diffed against the last applied snapshot so idle and streaming
/// frames never touch AppKit.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct MenuState {
    pub(crate) check_updates_enabled: bool,
    pub(crate) new_tab_enabled: bool,
    pub(crate) duplicate_tab_enabled: bool,
    pub(crate) toggle_background_enabled: bool,
    pub(crate) toggle_background_title: &'static str,
    pub(crate) peek_background_enabled: bool,
    pub(crate) peek_background_title: &'static str,
    pub(crate) close_tab_enabled: bool,
    /// `Close Pane` while the tab is split (`Cmd+W` closes the pane first),
    /// else `Close Tab`.
    pub(crate) close_tab_title: &'static str,
    pub(crate) split_enabled: bool,
    pub(crate) zoom_pane_enabled: bool,
    pub(crate) zoom_pane_title: &'static str,
    pub(crate) equalize_panes_enabled: bool,
    pub(crate) close_other_tabs_enabled: bool,
    pub(crate) close_tabs_to_right_enabled: bool,
    pub(crate) cut_enabled: bool,
    pub(crate) copy_enabled: bool,
    pub(crate) paste_enabled: bool,
    pub(crate) select_all_enabled: bool,
    pub(crate) command_output_enabled: bool,
    pub(crate) copy_path_enabled: bool,
    pub(crate) find_enabled: bool,
    pub(crate) find_step_enabled: bool,
    pub(crate) clear_scrollback_enabled: bool,
    pub(crate) theme_enabled: bool,
    pub(crate) active_theme: &'static str,
    pub(crate) zoom_in_enabled: bool,
    pub(crate) zoom_out_enabled: bool,
    pub(crate) zoom_reset_enabled: bool,
    pub(crate) prev_prompt_enabled: bool,
    pub(crate) next_prompt_enabled: bool,
    pub(crate) scroll_to_top_enabled: bool,
    pub(crate) scroll_to_bottom_enabled: bool,
    pub(crate) switch_tab_enabled: bool,
    pub(crate) move_tab_left_enabled: bool,
    pub(crate) move_tab_right_enabled: bool,
}

/// Where an Edit menu clipboard/selection command should be routed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditTarget {
    /// A focused egui text field (Find bar, Settings input, Logs filter).
    Egui,
    /// The active terminal grid / PTY.
    Terminal,
    /// Blocked by the modal Settings dialog (with no focused input) or the
    /// one-frame Find focus handoff.
    None,
}

pub(crate) fn edit_target_for(
    settings_open: bool,
    confirm_open: bool,
    search_focus_pending: bool,
    text_edit_focused: bool,
) -> EditTarget {
    if confirm_open {
        EditTarget::None
    } else if text_edit_focused {
        EditTarget::Egui
    } else if settings_open || search_focus_pending {
        EditTarget::None
    } else {
        EditTarget::Terminal
    }
}

impl App {
    pub(crate) fn edit_target(&self) -> EditTarget {
        let text_edit_focused = self
            .renderer
            .as_ref()
            .is_some_and(|r| r.text_edit_focused());
        edit_target_for(
            self.settings.open,
            self.confirm_close.is_some(),
            self.search_focus_pending(),
            text_edit_focused,
        )
    }

    /// Derive the dynamic menu bar state from `App`.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn menu_state(&self) -> MenuState {
        let text_edit = self
            .renderer
            .as_ref()
            .is_some_and(|r| r.text_edit_focused());
        self.menu_state_with_text_edit(text_edit)
    }

    /// Testable seam over [`Self::menu_state`] that accepts `text_edit`
    /// explicitly so headless tests can exercise focused egui text fields
    /// without a GPU renderer.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn menu_state_with_text_edit(&self, text_edit: bool) -> MenuState {
        let confirm_open = self.confirm_close.is_some();
        let modal_open = self.settings.open || confirm_open;
        let target = edit_target_for(
            self.settings.open,
            confirm_open,
            self.search_focus_pending(),
            text_edit,
        );
        let has_tab = self.active_tab().is_some();
        let (pane_count, pane_zoomed) = self
            .active_tab()
            .map_or((0, false), |t| (t.panes.len(), t.tree.zoomed().is_some()));
        let foreground = self.foreground_count();
        let background = self.background_count();
        let peeking = self.is_peeking();
        let active_fg = (!peeking && self.active < foreground).then_some(self.active);
        let active_has_selection = self
            .active_tab()
            .and_then(|t| t.selection)
            .is_some_and(|s| !s.is_empty());
        let active_has_cwd = self.active_tab().is_some_and(|t| t.current_cwd().is_some());
        let search_has_matches = self
            .active_tab()
            .is_some_and(|t| t.search.open && t.search.counter().1 > 0);
        let (active_is_alt, scrollback_len, scroll_offset) =
            self.active_tab().map_or((false, 0, 0), |t| {
                let g = t.terminal.grid();
                (g.is_alt(), g.scrollback_len(), g.scroll_offset())
            });
        let (has_command_output, can_prev_prompt, can_next_prompt) =
            self.active_tab().map_or((false, false, false), |t| {
                (
                    t.terminal.target_command_output().is_some(),
                    t.terminal.can_jump_prev_prompt(),
                    t.terminal.can_jump_next_prompt(),
                )
            });

        MenuState {
            check_updates_enabled: !confirm_open
                && self.settings.update_status.check_button != CheckButtonState::Unavailable,
            new_tab_enabled: !modal_open,
            duplicate_tab_enabled: !modal_open && active_fg.is_some(),
            toggle_background_enabled: !modal_open && has_tab,
            toggle_background_title: if peeking {
                "Bring Tab to Foreground"
            } else {
                "Send Tab to Background"
            },
            peek_background_enabled: !modal_open && (peeking || background > 0),
            peek_background_title: if peeking {
                "Return to Foreground Tab"
            } else {
                "Peek Background Tab"
            },
            close_tab_enabled: !modal_open && has_tab,
            close_tab_title: if pane_count > 1 {
                "Close Pane"
            } else {
                "Close Tab"
            },
            split_enabled: !modal_open && has_tab,
            zoom_pane_enabled: !modal_open && pane_count > 1,
            zoom_pane_title: if pane_zoomed {
                "Restore Panes"
            } else {
                "Zoom Pane"
            },
            equalize_panes_enabled: !modal_open && pane_count > 1,
            close_other_tabs_enabled: !modal_open && active_fg.is_some() && foreground > 1,
            close_tabs_to_right_enabled: !modal_open
                && active_fg.is_some_and(|i| i + 1 < foreground),
            cut_enabled: target == EditTarget::Egui,
            copy_enabled: target == EditTarget::Egui
                || (target == EditTarget::Terminal && active_has_selection),
            paste_enabled: target == EditTarget::Egui
                || (target == EditTarget::Terminal && has_tab),
            select_all_enabled: target == EditTarget::Egui
                || (target == EditTarget::Terminal && has_tab),
            command_output_enabled: target == EditTarget::Terminal
                && has_tab
                && !active_is_alt
                && has_command_output,
            copy_path_enabled: !modal_open && active_has_cwd,
            find_enabled: !modal_open && has_tab,
            find_step_enabled: !modal_open && search_has_matches,
            clear_scrollback_enabled: !modal_open
                && has_tab
                && !active_is_alt
                && (scrollback_len > 0 || scroll_offset > 0),
            theme_enabled: !confirm_open && self.settings.cli_theme_override.is_none(),
            active_theme: self.theme.name,
            zoom_in_enabled: !modal_open && self.can_zoom_in(),
            zoom_out_enabled: !modal_open && self.can_zoom_out(),
            zoom_reset_enabled: !modal_open && self.is_zoomed(),
            prev_prompt_enabled: target == EditTarget::Terminal
                && has_tab
                && !active_is_alt
                && can_prev_prompt,
            next_prompt_enabled: target == EditTarget::Terminal
                && has_tab
                && !active_is_alt
                && can_next_prompt,
            scroll_to_top_enabled: !modal_open
                && has_tab
                && !active_is_alt
                && scroll_offset < scrollback_len,
            scroll_to_bottom_enabled: !modal_open && has_tab && !active_is_alt && scroll_offset > 0,
            switch_tab_enabled: !modal_open && (foreground > 1 || peeking),
            move_tab_left_enabled: !modal_open && active_fg.is_some_and(|i| i > 0),
            move_tab_right_enabled: !modal_open && active_fg.is_some_and(|i| i + 1 < foreground),
        }
    }

    /// Push changed dynamic menu state to the macOS menu bar. No-op when
    /// unchanged (idle frames never touch AppKit).
    pub(crate) fn sync_menu(&mut self, force: bool) {
        #[cfg(target_os = "macos")]
        {
            if self.menu.is_none() {
                return;
            }
            let state = self.menu_state();
            if let Some(menu) = self.menu.as_mut() {
                menu.apply_state(&state, force);
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = force;
    }

    /// Rebuild and reinstall the macOS menu bar when `[input]` shortcut keys or
    /// modifier toggles changed. Works around `muda` 0.19's `set_accelerator(None)`
    /// leaving an existing `NSMenuItem.keyEquivalent` intact on macOS.
    pub(crate) fn rebuild_menu_if_shortcuts_changed(&mut self) {
        #[cfg(target_os = "macos")]
        {
            let shortcuts = MenuShortcuts::from_input(&self.config.input);
            if self
                .menu
                .as_ref()
                .is_none_or(|m| m.shortcuts() == &shortcuts)
            {
                return;
            }
            match crate::menu::NativeMenu::new(&shortcuts) {
                Ok(mut native) => {
                    native.install();
                    let state = self.menu_state();
                    native.apply_state(&state, true);
                    self.menu = Some(native);
                }
                Err(e) => {
                    log::warn!("failed to refresh native menu shortcuts ({e})");
                }
            }
        }
    }

    /// Select the active tab's buffer: full scrollback + visible screen on the
    /// primary screen, or visible rows only while the alternate screen is
    /// active.
    pub(crate) fn select_all(&mut self) -> bool {
        let Some(tab) = self.active_tab_mut() else {
            return false;
        };
        let grid = tab.terminal.grid();
        let cols = grid.cols();
        let rows = grid.rows();
        if cols == 0 || rows == 0 {
            return false;
        }
        let first_line = if grid.is_alt() {
            grid.scrollback_len()
        } else {
            0
        };
        let last_line = grid.total_lines().saturating_sub(1);
        tab.selecting = false;
        tab.select_mode = SelectMode::Char;
        tab.select_anchor = None;
        tab.selection = Some(Selection {
            anchor: CellPos {
                x: 0,
                y: first_line,
            },
            active: CellPos {
                x: cols - 1,
                y: last_line,
            },
        });
        if let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
        true
    }

    /// Clear the active tab's scrollback history and return to the live bottom,
    /// rebasing any surviving selection and invalidating open search matches.
    pub(crate) fn clear_active_scrollback(&mut self) -> bool {
        let cleared = {
            let Some(tab) = self.active_tab_mut() else {
                return false;
            };
            let dropped_before = tab.terminal.grid().history_dropped();
            if !tab.terminal.clear_scrollback() {
                return false;
            }
            let evicted = tab
                .terminal
                .grid()
                .history_dropped()
                .saturating_sub(dropped_before) as usize;
            tab.rebase_selection(evicted);
            tab.search.invalidate();
            true
        };
        if cleared && let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
        cleared
    }

    pub(crate) fn scroll_active_to_top(&mut self) -> bool {
        let changed = self
            .active_tab_mut()
            .is_some_and(|t| t.terminal.scroll_to_top());
        if changed && let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
        changed
    }

    pub(crate) fn scroll_active_to_bottom(&mut self) -> bool {
        let changed = self
            .active_tab_mut()
            .is_some_and(|t| t.terminal.scroll_to_bottom());
        if changed && let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
        changed
    }

    /// Switch the live theme from `View → Theme` and persist via `ConfigSaver`.
    /// No-op while a CLI `--theme` override owns the session.
    pub(crate) fn select_theme_from_menu(&mut self, name: &str) -> bool {
        if self.settings.cli_theme_override.is_some()
            || crate::theme::Theme::from_name(name).is_none()
        {
            return false;
        }
        if self.config.theme.name == name && self.theme.name == name {
            return false;
        }
        let before = self.config.clone();
        self.config.theme.name = name.to_string();
        self.apply_settings_changes(&before);
        self.save_config_from_settings();
        true
    }

    fn active_foreground_id(&self) -> Option<u64> {
        let foreground = self.foreground_count();
        (!self.is_peeking() && self.active < foreground).then(|| self.tabs[self.active].id)
    }

    fn open_help_url(&self, url: &str) {
        match crate::links::open(url) {
            Ok(pid) => log::info!("opened help link {url:?} (pid {pid})"),
            Err(OpenError::Rejected | OpenError::NotFound) => {
                log::debug!("refusing to open help link {url:?}");
            }
            Err(OpenError::Spawn(e)) => log::warn!("failed to open help link {url:?}: {e}"),
        }
    }

    /// Dispatch a native menu bar activation.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn handle_menu_action(
        &mut self,
        action: MenuAction,
        key_repeat: bool,
    ) -> MenuOutcome {
        // While a close-confirmation modal is open, only Quit / Close Window
        // may escalate a tab-close prompt; every other menu command is blocked.
        if self.confirm_close.is_some()
            && !matches!(action, MenuAction::Quit | MenuAction::CloseWindow)
        {
            return MenuOutcome::Continue;
        }
        match action {
            MenuAction::Quit => {
                if !key_repeat && self.request_quit(false) {
                    return MenuOutcome::Exit;
                }
            }
            MenuAction::CheckForUpdates => {
                if self.settings.update_status.check_button == CheckButtonState::Unavailable {
                    return MenuOutcome::Continue;
                }
                self.cancel_tab_drag();
                self.bg_popover_open = false;
                self.tab_menu = None;
                self.tab_hover.dismiss(false);
                if !self.settings.open
                    && let Some(r) = self.renderer.as_mut()
                {
                    r.surrender_egui_focus();
                }
                self.settings.section = SettingsSection::Updates;
                self.settings.open = true;
                self.settings.notice = None;
                self.on_update_action(UpdateAction::CheckNow);
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            MenuAction::OpenSettings => {
                self.cancel_tab_drag();
                self.bg_popover_open = false;
                self.tab_menu = None;
                self.tab_hover.dismiss(false);
                if !self.settings.open
                    && let Some(r) = self.renderer.as_mut()
                {
                    r.surrender_egui_focus();
                }
                self.settings.open = true;
                self.settings.notice = None;
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            MenuAction::OpenLogs => {
                self.cancel_tab_drag();
                self.bg_popover_open = false;
                self.tab_menu = None;
                self.tab_hover.dismiss(false);
                self.logs.show();
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            MenuAction::OpenWhatsNew => {
                self.cancel_tab_drag();
                self.bg_popover_open = false;
                self.tab_menu = None;
                self.tab_hover.dismiss(false);
                self.open_whatsnew_from_menu();
            }
            MenuAction::NewTab => {
                if !self.settings.open {
                    self.spawn_tab_for_window();
                }
            }
            MenuAction::DuplicateTab => {
                if !self.settings.open
                    && let Some(id) = self.active_foreground_id()
                {
                    self.duplicate_tab(id);
                }
            }
            MenuAction::ToggleBackgroundTab => {
                if !self.settings.open {
                    self.toggle_background_tab();
                }
            }
            MenuAction::TogglePeekBackground => {
                if !self.settings.open {
                    self.toggle_peek_background();
                }
            }
            MenuAction::CloseTab => {
                if !key_repeat && !self.settings.open && self.request_close_active_pane() {
                    return MenuOutcome::Exit;
                }
            }
            MenuAction::SplitRight => {
                if !key_repeat && !self.settings.open {
                    self.run_pane_command(crate::input::PaneShortcut::SplitRight);
                }
            }
            MenuAction::SplitDown => {
                if !key_repeat && !self.settings.open {
                    self.run_pane_command(crate::input::PaneShortcut::SplitDown);
                }
            }
            MenuAction::TogglePaneZoom => {
                if !key_repeat && !self.settings.open {
                    self.run_pane_command(crate::input::PaneShortcut::ToggleZoom);
                }
            }
            MenuAction::EqualizePanes => {
                if !key_repeat && !self.settings.open {
                    self.run_pane_command(crate::input::PaneShortcut::Equalize);
                }
            }
            MenuAction::CloseOtherTabs => {
                if !self.settings.open
                    && let Some(id) = self.active_foreground_id()
                {
                    self.request_close_other_tabs(id);
                }
            }
            MenuAction::CloseTabsToRight => {
                if !self.settings.open
                    && let Some(id) = self.active_foreground_id()
                {
                    self.request_close_tabs_to_right(id);
                }
            }
            MenuAction::CloseWindow => {
                if !key_repeat && self.request_close_window() {
                    return MenuOutcome::Exit;
                }
            }
            MenuAction::Cut => {
                if self.edit_target() == EditTarget::Egui
                    && let Some(r) = self.renderer.as_mut()
                {
                    r.push_egui_event(egui::Event::Cut);
                    if let Some(w) = self.window.as_ref() {
                        w.request_redraw();
                    }
                }
            }
            MenuAction::Copy => match self.edit_target() {
                EditTarget::Egui => {
                    if let Some(r) = self.renderer.as_mut() {
                        r.push_egui_event(egui::Event::Copy);
                        if let Some(w) = self.window.as_ref() {
                            w.request_redraw();
                        }
                    }
                }
                EditTarget::Terminal => self.copy_selection(),
                EditTarget::None => {}
            },
            MenuAction::Paste => match self.edit_target() {
                EditTarget::Egui => {
                    if let Some(contents) = self.clipboard_text() {
                        let contents = contents.replace("\r\n", "\n");
                        if !contents.is_empty()
                            && let Some(r) = self.renderer.as_mut()
                        {
                            r.push_egui_event(egui::Event::Paste(contents));
                            if let Some(w) = self.window.as_ref() {
                                w.request_redraw();
                            }
                        }
                    }
                }
                EditTarget::Terminal => {
                    self.note_input();
                    self.paste_from_clipboard();
                }
                EditTarget::None => {}
            },
            MenuAction::SelectAll => match self.edit_target() {
                EditTarget::Egui => {
                    if let Some(r) = self.renderer.as_mut() {
                        r.push_egui_event(egui::Event::Key {
                            key: egui::Key::A,
                            physical_key: Some(egui::Key::A),
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::COMMAND,
                        });
                        if let Some(w) = self.window.as_ref() {
                            w.request_redraw();
                        }
                    }
                }
                EditTarget::Terminal => {
                    self.select_all();
                }
                EditTarget::None => {}
            },
            MenuAction::SelectCommandOutput => {
                if self.edit_target() == EditTarget::Terminal {
                    self.select_command_output();
                }
            }
            MenuAction::CopyCommandOutput => {
                if self.edit_target() == EditTarget::Terminal {
                    self.copy_command_output();
                }
            }
            MenuAction::CopyPath => {
                if !self.settings.open
                    && let Some(id) = self.active_tab().map(|t| t.id)
                {
                    self.copy_tab_path(id);
                }
            }
            MenuAction::Find => {
                if !self.settings.open {
                    self.focus_search();
                }
            }
            MenuAction::FindNext => {
                if !self.settings.open && self.search_open() {
                    self.step_search(true);
                }
            }
            MenuAction::FindPrevious => {
                if !self.settings.open && self.search_open() {
                    self.step_search(false);
                }
            }
            MenuAction::ClearScrollback => {
                if !self.settings.open {
                    self.clear_active_scrollback();
                }
            }
            MenuAction::SelectTheme(name) => {
                self.select_theme_from_menu(name);
            }
            MenuAction::ZoomIn => {
                if !self.settings.open {
                    self.zoom_in();
                }
            }
            MenuAction::ZoomOut => {
                if !self.settings.open {
                    self.zoom_out();
                }
            }
            MenuAction::ZoomReset => {
                if !self.settings.open {
                    self.zoom_reset();
                }
            }
            MenuAction::PreviousPrompt => {
                if self.edit_target() == EditTarget::Terminal {
                    self.jump_prev_prompt();
                }
            }
            MenuAction::NextPrompt => {
                if self.edit_target() == EditTarget::Terminal {
                    self.jump_next_prompt();
                }
            }
            MenuAction::ScrollToTop => {
                if !self.settings.open {
                    self.scroll_active_to_top();
                }
            }
            MenuAction::ScrollToBottom => {
                if !self.settings.open {
                    self.scroll_active_to_bottom();
                }
            }
            MenuAction::PreviousTab => {
                if !self.settings.open {
                    self.switch_relative(-1);
                }
            }
            MenuAction::NextTab => {
                if !self.settings.open {
                    self.switch_relative(1);
                }
            }
            MenuAction::MoveTabLeft => {
                if !self.settings.open
                    && let Some(id) = self.active_foreground_id()
                {
                    self.move_tab_by(id, -1);
                }
            }
            MenuAction::MoveTabRight => {
                if !self.settings.open
                    && let Some(id) = self.active_foreground_id()
                {
                    self.move_tab_by(id, 1);
                }
            }
            MenuAction::OpenDocs => self.open_help_url(DOCS_URL),
            MenuAction::OpenReleases => self.open_help_url(RELEASES_URL),
            MenuAction::ReportIssue => self.open_help_url(ISSUES_URL),
        }
        MenuOutcome::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{AppStartup, Tab};
    use crate::config::Config;
    use crate::logbuf::LogBuffer;
    use crate::term::Terminal;
    use crate::theme::Theme;
    use std::sync::{Arc, Mutex};

    fn test_app(tabs: usize, cli_theme: Option<&str>) -> App {
        let mut config = Config::default();
        // Disable automatic updates in tests so no background check is ever
        // scheduled.
        config.update.enabled = false;
        let theme = cli_theme.and_then(Theme::from_name).unwrap_or_default();
        let mut app = App::new(
            None,
            theme,
            config,
            AppStartup {
                config_path_override: None,
                cli_theme: cli_theme.map(str::to_string),
                config_corrupt: false,
            },
            Arc::new(Mutex::new(LogBuffer::new(16))),
        );
        for id in 0..tabs {
            let (pty, _, _) = crate::pty::test_support::session();
            let mut terminal = Terminal::new(10, 3, theme);
            terminal
                .feed(format!("sb0-{id}\r\nsb1-{id}\r\nl0-{id}\r\nl1-{id}\r\nl2-{id}").as_bytes());
            app.tabs.push(Tab::new(id as u64, terminal, pty));
        }
        app.next_tab_id = tabs as u64;
        app
    }

    #[test]
    fn shortcuts_follow_input_config_and_avoid_collisions() {
        let defaults = MenuShortcuts::from_input(&InputConfig::default());
        assert_eq!(defaults.new_tab, Some(MenuShortcut::char(false, 't')));
        assert_eq!(defaults.close_tab, Some(MenuShortcut::char(false, 'w')));
        assert_eq!(defaults.close_window, Some(MenuShortcut::char(true, 'w')));
        assert_eq!(
            defaults.toggle_background,
            Some(MenuShortcut::char(false, 'b'))
        );
        assert_eq!(
            defaults.peek_background,
            Some(MenuShortcut::char(true, 'b'))
        );
        assert_eq!(defaults.cut, Some(MenuShortcut::char(false, 'x')));
        assert_eq!(defaults.copy, Some(MenuShortcut::char(false, 'c')));
        assert_eq!(defaults.paste, Some(MenuShortcut::char(false, 'v')));
        assert_eq!(defaults.select_all, Some(MenuShortcut::char(false, 'a')));
        assert_eq!(
            defaults.select_command_output,
            Some(MenuShortcut::char(true, 'a'))
        );
        assert_eq!(
            defaults.copy_command_output,
            Some(MenuShortcut::char(true, 'c'))
        );
        assert_eq!(defaults.find, Some(MenuShortcut::char(false, 'f')));
        assert_eq!(defaults.find_next, Some(MenuShortcut::char(false, 'g')));
        assert_eq!(defaults.find_prev, Some(MenuShortcut::char(true, 'g')));
        assert_eq!(
            defaults.clear_scrollback,
            Some(MenuShortcut::char(false, 'k'))
        );
        assert_eq!(defaults.zoom_in, Some(MenuShortcut::char(false, '+')));
        assert_eq!(defaults.zoom_out, Some(MenuShortcut::char(false, '-')));
        assert_eq!(defaults.zoom_reset, Some(MenuShortcut::char(false, '0')));
        assert_eq!(
            defaults.prev_prompt,
            Some(MenuShortcut {
                shift: false,
                key: MenuKey::ArrowUp
            })
        );
        assert_eq!(
            defaults.next_prompt,
            Some(MenuShortcut {
                shift: false,
                key: MenuKey::ArrowDown
            })
        );

        // Disabling a super toggle drops the menu accelerator so AppKit stops
        // intercepting that key.
        let custom = InputConfig {
            copy_super: false,
            new_tab_key: "k".to_string(), // collides with default Cmd+K
            close_tab_key: "q".to_string(), // collides with reserved Cmd+Q
            search_key: "0".to_string(),  // collides with default Cmd+0
            background_key: "a".to_string(), // peek_super_shift collides with Cmd+Shift+A
            prompt_jump_super: false,
            ..InputConfig::default()
        };
        let resolved = MenuShortcuts::from_input(&custom);
        assert_eq!(resolved.copy, None);
        assert_eq!(resolved.new_tab, Some(MenuShortcut::char(false, 'k')));
        assert_eq!(
            resolved.clear_scrollback, None,
            "user-configured [input] shortcut wins over secondary Cmd+K"
        );
        assert_eq!(
            resolved.close_tab, None,
            "reserved OS shortcut Cmd+Q cannot be shadowed"
        );
        assert_eq!(
            resolved.zoom_reset, None,
            "user-configured [input] shortcut wins over Cmd+0"
        );
        assert_eq!(
            resolved.select_command_output, None,
            "user-configured peek Cmd+Shift+A wins over Select Command Output"
        );
        assert_eq!(resolved.prev_prompt, None);
        assert_eq!(resolved.next_prompt, None);

        let no_zoom = InputConfig {
            zoom_super: false,
            ..InputConfig::default()
        };
        let resolved = MenuShortcuts::from_input(&no_zoom);
        assert_eq!(resolved.zoom_in, None);
        assert_eq!(resolved.zoom_out, None);
        assert_eq!(resolved.zoom_reset, None);
    }

    #[test]
    fn edit_target_respects_text_focus_settings_confirm_and_pending_search() {
        assert_eq!(
            edit_target_for(false, false, false, false),
            EditTarget::Terminal
        );
        assert_eq!(edit_target_for(false, false, false, true), EditTarget::Egui);
        assert_eq!(edit_target_for(true, false, false, true), EditTarget::Egui);
        assert_eq!(edit_target_for(true, false, false, false), EditTarget::None);
        assert_eq!(edit_target_for(false, false, true, false), EditTarget::None);
        assert_eq!(edit_target_for(false, false, true, true), EditTarget::Egui);
        // Confirmation modal blocks Edit routing even when a text field underneath had focus.
        assert_eq!(edit_target_for(false, true, false, false), EditTarget::None);
        assert_eq!(edit_target_for(false, true, false, true), EditTarget::None);
        assert_eq!(edit_target_for(true, true, false, true), EditTarget::None);
    }

    #[test]
    fn menu_state_tracks_tabs_selection_scroll_search_settings_and_theme() {
        let mut app = test_app(3, None);
        app.active = 1;
        app.tabs[1].spawn_cwd = Some("/tmp".into());

        // Normal terminal focus on middle foreground tab with scrollback.
        let s = app.menu_state_with_text_edit(false);
        assert!(s.new_tab_enabled);
        assert!(s.duplicate_tab_enabled);
        assert!(s.toggle_background_enabled);
        assert_eq!(s.toggle_background_title, "Send Tab to Background");
        assert!(!s.peek_background_enabled);
        assert_eq!(s.peek_background_title, "Peek Background Tab");
        assert!(s.close_tab_enabled);
        assert!(s.close_other_tabs_enabled);
        assert!(s.close_tabs_to_right_enabled);
        assert!(!s.cut_enabled);
        assert!(!s.copy_enabled, "no selection yet");
        assert!(s.paste_enabled);
        assert!(s.select_all_enabled);
        assert!(s.copy_path_enabled);
        assert!(s.find_enabled);
        assert!(!s.find_step_enabled);
        assert!(s.clear_scrollback_enabled);
        assert!(s.theme_enabled);
        assert_eq!(s.active_theme, "tokyo-night");
        assert!(s.scroll_to_top_enabled);
        assert!(!s.scroll_to_bottom_enabled);
        assert!(s.switch_tab_enabled);
        assert!(s.move_tab_left_enabled);
        assert!(s.move_tab_right_enabled);

        // Selecting text enables Copy; scrolling up enables Scroll to Bottom.
        assert!(app.select_all());
        assert!(app.scroll_active_to_top());
        let s = app.menu_state_with_text_edit(false);
        assert!(s.copy_enabled);
        assert!(!s.scroll_to_top_enabled);
        assert!(s.scroll_to_bottom_enabled);

        // Open search with matches enables Find Next / Previous.
        app.focus_search();
        app.tabs[1].search.focus_requested = false;
        app.tabs[1].search.query = "sb0".into();
        app.tabs[1].search.query_changed();
        app.refresh_search();
        assert!(app.menu_state_with_text_edit(false).find_step_enabled);
        // Focused egui text edit enables Cut/Copy/Paste/Select All even without
        // a terminal selection.
        app.tabs[1].selection = None;
        let s = app.menu_state_with_text_edit(true);
        assert!(s.cut_enabled && s.copy_enabled && s.paste_enabled && s.select_all_enabled);

        // Parking tab 2 enables Peek; peeking flips dynamic background titles
        // and disables foreground-only actions.
        app.park_tab(2);
        assert!(app.menu_state_with_text_edit(false).peek_background_enabled);
        app.toggle_peek_background();
        let s = app.menu_state_with_text_edit(false);
        assert_eq!(s.toggle_background_title, "Bring Tab to Foreground");
        assert_eq!(s.peek_background_title, "Return to Foreground Tab");
        assert!(!s.duplicate_tab_enabled);
        assert!(!s.close_other_tabs_enabled);
        assert!(!s.close_tabs_to_right_enabled);
        assert!(!s.move_tab_left_enabled);
        assert!(!s.move_tab_right_enabled);

        // Settings modal disables tab/scroll/find/clear actions, while still
        // allowing Cut/Copy/Paste/Select All when a settings text field has
        // focus.
        app.settings.open = true;
        let s_modal = app.menu_state_with_text_edit(false);
        assert!(!s_modal.new_tab_enabled);
        assert!(!s_modal.close_tab_enabled);
        assert!(!s_modal.find_enabled);
        assert!(!s_modal.clear_scrollback_enabled);
        assert!(!s_modal.cut_enabled && !s_modal.copy_enabled && !s_modal.paste_enabled);
        let s_modal_edit = app.menu_state_with_text_edit(true);
        assert!(
            s_modal_edit.cut_enabled
                && s_modal_edit.copy_enabled
                && s_modal_edit.paste_enabled
                && s_modal_edit.select_all_enabled
        );
    }

    #[test]
    fn select_all_covers_full_primary_buffer_and_visible_alt_screen_only() {
        let mut app = test_app(1, None);
        assert!(app.select_all());
        assert_eq!(
            app.tabs[0].selection,
            Some(Selection {
                anchor: CellPos { x: 0, y: 0 },
                active: CellPos { x: 9, y: 4 },
            })
        );

        app.tabs[0].terminal.feed(b"\x1b[?1049hALT");
        assert!(app.tabs[0].terminal.is_alt());
        assert!(app.select_all());
        assert_eq!(
            app.tabs[0].selection,
            Some(Selection {
                anchor: CellPos { x: 0, y: 2 },
                active: CellPos { x: 9, y: 4 },
            }),
            "alt screen selects visible rows only, never hidden primary scrollback"
        );
    }

    #[test]
    fn clear_scrollback_rebases_selection_and_invalidates_search() {
        let mut app = test_app(1, None);
        // Selection entirely on the live screen (rows 2..=3 with 2 scrollback lines).
        app.tabs[0].selection = Some(Selection {
            anchor: CellPos { x: 1, y: 2 },
            active: CellPos { x: 4, y: 3 },
        });
        app.focus_search();
        app.tabs[0].search.focus_requested = false;
        app.tabs[0].search.query = "sb0".into();
        app.tabs[0].search.query_changed();
        app.refresh_search();
        assert_eq!(app.tabs[0].search.counter().1, 1);

        assert!(app.clear_active_scrollback());
        assert_eq!(app.tabs[0].terminal.grid().scrollback_len(), 0);
        assert_eq!(
            app.tabs[0].selection,
            Some(Selection {
                anchor: CellPos { x: 1, y: 0 },
                active: CellPos { x: 4, y: 1 },
            })
        );
        // Search immediately rescans on refresh without waiting for debounce.
        app.refresh_search();
        assert_eq!(app.tabs[0].search.counter().1, 0);

        // Selection touching cleared scrollback is dropped cleanly.
        app.tabs[0].terminal.feed(b"\r\na\r\nb\r\nc");
        app.tabs[0].selection = Some(Selection {
            anchor: CellPos { x: 0, y: 0 },
            active: CellPos { x: 2, y: 2 },
        });
        assert!(app.clear_active_scrollback());
        assert_eq!(app.tabs[0].selection, None);
    }

    #[test]
    fn close_actions_ignore_key_repeat_and_return_exit_when_done() {
        let mut app = test_app(2, None);
        assert_eq!(
            app.handle_menu_action(MenuAction::CloseTab, true),
            MenuOutcome::Continue
        );
        assert_eq!(app.tabs.len(), 2, "key repeat must not close a tab");
        assert_eq!(
            app.handle_menu_action(MenuAction::CloseWindow, true),
            MenuOutcome::Continue
        );

        assert_eq!(
            app.handle_menu_action(MenuAction::CloseTab, false),
            MenuOutcome::Continue
        );
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(
            app.handle_menu_action(MenuAction::CloseTab, false),
            MenuOutcome::Exit
        );
        assert!(app.tabs.is_empty());

        let mut app = test_app(2, None);
        assert_eq!(
            app.handle_menu_action(MenuAction::CloseWindow, false),
            MenuOutcome::Exit
        );

        // Quit ignores key repeat, exits when idle, and prompts when a tab is running.
        let mut app = test_app(2, None);
        assert_eq!(
            app.handle_menu_action(MenuAction::Quit, true),
            MenuOutcome::Continue
        );
        assert_eq!(
            app.handle_menu_action(MenuAction::Quit, false),
            MenuOutcome::Exit
        );

        let mut app = test_app(2, None);
        app.tabs[0].running = true;
        assert_eq!(
            app.handle_menu_action(MenuAction::Quit, false),
            MenuOutcome::Continue
        );
        assert!(app.confirm_close.is_some());
        let s = app.menu_state_with_text_edit(true);
        assert!(!s.new_tab_enabled && !s.close_tab_enabled && !s.theme_enabled);
        assert!(!s.cut_enabled && !s.copy_enabled && !s.paste_enabled);
        // Opening Settings/Logs is blocked while the confirmation modal is open.
        app.handle_menu_action(MenuAction::OpenSettings, false);
        app.handle_menu_action(MenuAction::OpenLogs, false);
        app.handle_menu_action(MenuAction::OpenWhatsNew, false);
        assert!(!app.settings.open && !app.logs.open && app.whatsnew.is_none());
    }

    /// Help → What's New… shows the running version's notes, replaces an
    /// open window, and a menu-opened window has no marker to write.
    #[test]
    fn whats_new_opens_from_the_help_menu_and_gates_pointer_input() {
        let mut app = test_app(2, None);
        assert!(app.whatsnew.is_none());
        app.handle_menu_action(MenuAction::OpenWhatsNew, false);
        let window = app.whatsnew.as_ref().expect("window opens");
        assert_eq!(window.view.entries.len(), 1);
        assert_eq!(
            window.view.entries[0].version.to_string(),
            crate::update::RUNNING_VERSION
        );
        // Pane dividers cannot be grabbed through the window.
        assert!(!app.begin_pane_drag());
        // Reopening keeps a single window.
        app.handle_menu_action(MenuAction::OpenWhatsNew, false);
        assert!(app.whatsnew.is_some());
        // Closing drops it; a menu window records nothing.
        app.close_whatsnew();
        assert!(app.whatsnew.is_none());
    }

    #[test]
    fn settings_modal_blocks_terminal_menu_actions_but_allows_panels() {
        let mut app = test_app(2, None);
        app.settings.open = true;
        assert_eq!(
            app.handle_menu_action(MenuAction::CloseTab, false),
            MenuOutcome::Continue
        );
        assert_eq!(app.tabs.len(), 2);
        app.handle_menu_action(MenuAction::ClearScrollback, false);
        assert_eq!(app.tabs[0].terminal.grid().scrollback_len(), 2);
        app.handle_menu_action(MenuAction::Find, false);
        assert!(!app.search_open());

        app.handle_menu_action(MenuAction::OpenLogs, false);
        assert!(app.logs.open);
    }

    #[test]
    fn theme_selection_applies_live_and_respects_cli_override() {
        let mut app = test_app(1, None);
        assert_eq!(app.theme.name, "tokyo-night");
        assert!(app.theme.bold_is_bright);
        let old = app.config.clone();
        app.config.theme.bold_is_bright = false;
        app.apply_settings_changes(&old);
        app.handle_menu_action(MenuAction::SelectTheme("vscode"), false);
        assert_eq!(app.theme.name, "vscode");
        assert!(
            !app.theme.bold_is_bright,
            "menu theme switch keeps bold_is_bright"
        );
        assert_eq!(app.config.theme.name, "vscode");
        assert!(!app.config.theme.bold_is_bright);
        assert!(
            app.config_saver.deadline().is_some(),
            "theme change queues ConfigSaver"
        );

        let mut cli_app = test_app(1, Some("tomorrow-night"));
        assert!(!cli_app.menu_state_with_text_edit(false).theme_enabled);
        assert_eq!(cli_app.theme.name, "tomorrow-night");
        cli_app.handle_menu_action(MenuAction::SelectTheme("vscode"), false);
        assert_eq!(cli_app.theme.name, "tomorrow-night");
        assert_eq!(cli_app.config.theme.name, "tokyo-night");
    }

    #[test]
    fn check_for_updates_opens_updates_section_and_ignores_unavailable() {
        let mut app = test_app(1, None);
        app.settings.update_status.check_button = CheckButtonState::Unavailable;
        assert!(!app.menu_state_with_text_edit(false).check_updates_enabled);
        app.handle_menu_action(MenuAction::CheckForUpdates, false);
        assert!(!app.settings.open);

        // Busy (in-progress check): opens Settings → Updates without spawning
        // any network job.
        app.update
            .apply_event(crate::update::state::Event::CheckStarted);
        app.settings.update_status = app.update.status_view();
        assert_eq!(
            app.settings.update_status.check_button,
            CheckButtonState::Busy
        );
        assert!(!app.update.can_check());
        assert!(app.menu_state_with_text_edit(false).check_updates_enabled);
        app.handle_menu_action(MenuAction::CheckForUpdates, false);
        assert!(app.settings.open);
        assert_eq!(app.settings.section, SettingsSection::Updates);
    }

    #[test]
    fn shell_view_and_window_menu_actions_route_to_tab_and_scroll_operations() {
        let mut app = test_app(4, None);
        app.active = 1;

        // Tab navigation and reordering.
        app.handle_menu_action(MenuAction::NextTab, false);
        assert_eq!(app.tabs[app.active].id, 2);
        app.handle_menu_action(MenuAction::PreviousTab, false);
        assert_eq!(app.tabs[app.active].id, 1);
        app.handle_menu_action(MenuAction::MoveTabLeft, false);
        assert_eq!(app.active, 0);
        assert_eq!(app.tabs[0].id, 1);
        app.handle_menu_action(MenuAction::MoveTabRight, false);
        assert_eq!(app.active, 1);
        assert_eq!(app.tabs[1].id, 1);

        // Background park / peek / unpark.
        app.handle_menu_action(MenuAction::ToggleBackgroundTab, false);
        assert_eq!(app.background_count(), 1);
        assert!(!app.is_peeking());
        app.handle_menu_action(MenuAction::TogglePeekBackground, false);
        assert!(app.is_peeking());
        assert_eq!(app.tabs[app.active].id, 1);
        app.handle_menu_action(MenuAction::ToggleBackgroundTab, false);
        assert!(!app.is_peeking());
        assert_eq!(app.background_count(), 0);

        // Bulk foreground closes.
        app.active = 1;
        app.handle_menu_action(MenuAction::CloseTabsToRight, false);
        assert_eq!(app.foreground_count(), 2);
        app.handle_menu_action(MenuAction::CloseOtherTabs, false);
        assert_eq!(app.foreground_count(), 1);

        // Scroll and Find navigation.
        app.handle_menu_action(MenuAction::ScrollToTop, false);
        assert_eq!(app.tabs[0].terminal.scroll_offset(), 2);
        app.handle_menu_action(MenuAction::ScrollToBottom, false);
        assert_eq!(app.tabs[0].terminal.scroll_offset(), 0);

        app.handle_menu_action(MenuAction::Find, false);
        assert!(app.search_open());
        app.tabs[0].search.focus_requested = false;
        app.tabs[0].search.query = "l".into();
        app.tabs[0].search.query_changed();
        app.refresh_search();
        let (first, total) = app.tabs[0].search.counter();
        assert!(total >= 2);
        app.handle_menu_action(MenuAction::FindNext, false);
        assert_ne!(app.tabs[0].search.counter().0, first);
        app.handle_menu_action(MenuAction::FindPrevious, false);
        assert_eq!(app.tabs[0].search.counter().0, first);
    }

    #[test]
    fn zoom_is_session_only_clamped_and_cleared_by_settings_font_size_edit() {
        let mut app = test_app(1, None);
        let base = app.config.font.size;
        assert_eq!(app.effective_font_size(), base);
        assert!(!app.is_zoomed());
        let s = app.menu_state_with_text_edit(false);
        assert!(s.zoom_in_enabled && s.zoom_out_enabled && !s.zoom_reset_enabled);

        // Zoom in (including key repeat): updates effective size without
        // mutating config.toml or queueing ConfigSaver.
        app.handle_menu_action(MenuAction::ZoomIn, false);
        app.handle_menu_action(MenuAction::ZoomIn, true);
        assert_eq!(app.effective_font_size(), base + 2.0);
        assert_eq!(app.config.font.size, base);
        assert!(app.config_saver.deadline().is_none());
        assert!(app.menu_state_with_text_edit(false).zoom_reset_enabled);

        // Stepping back to baseline clears the override cleanly.
        assert!(app.zoom_out());
        assert!(app.zoom_out());
        assert_eq!(app.effective_font_size(), base);
        assert!(!app.is_zoomed());
        assert!(!app.menu_state_with_text_edit(false).zoom_reset_enabled);
        assert!(!app.zoom_reset());

        // Reset restores configured size.
        assert!(app.zoom_out());
        assert_eq!(app.effective_font_size(), base - 1.0);
        app.handle_menu_action(MenuAction::ZoomReset, false);
        assert_eq!(app.effective_font_size(), base);
        assert!(!app.is_zoomed());

        // Clamping at MIN_FONT_SIZE / MAX_FONT_SIZE disables the boundary item.
        app.font_size_override = Some(crate::config::MAX_FONT_SIZE);
        assert!(!app.can_zoom_in());
        assert!(!app.menu_state_with_text_edit(false).zoom_in_enabled);
        assert!(!app.zoom_in());
        app.font_size_override = Some(crate::config::MIN_FONT_SIZE);
        assert!(!app.can_zoom_out());
        assert!(!app.menu_state_with_text_edit(false).zoom_out_enabled);
        assert!(!app.zoom_out());

        // Settings modal blocks zoom actions and disables menu items.
        app.font_size_override = Some(base + 3.0);
        app.settings.open = true;
        let s_modal = app.menu_state_with_text_edit(false);
        assert!(
            !s_modal.zoom_in_enabled && !s_modal.zoom_out_enabled && !s_modal.zoom_reset_enabled
        );
        app.handle_menu_action(MenuAction::ZoomIn, false);
        assert_eq!(app.effective_font_size(), base + 3.0);
        app.settings.open = false;

        // Non-size settings edit preserves active zoom; editing `[font] size`
        // clears the temporary override and adopts the new saved size.
        let before = app.config.clone();
        app.config.font.family = "sans".into();
        app.apply_settings_changes(&before);
        assert_eq!(app.effective_font_size(), base + 3.0);
        assert!(app.is_zoomed());

        let before = app.config.clone();
        app.config.font.size = 18.0;
        app.apply_settings_changes(&before);
        assert_eq!(app.effective_font_size(), 18.0);
        assert!(!app.is_zoomed());
    }

    #[test]
    fn menu_state_and_actions_cover_osc133_prompt_jump_and_command_output() {
        let mut app = test_app(1, None);
        // No OSC 133 marks yet: prompt jump and command output are disabled.
        let s0 = app.menu_state_with_text_edit(false);
        assert!(!s0.command_output_enabled);
        assert!(!s0.prev_prompt_enabled);
        assert!(!s0.next_prompt_enabled);

        app.tabs[0].terminal.feed(
            b"\x1b]133;A\x07$ c1\r\n\x1b]133;C\x07out1\r\n\x1b]133;D;0\x07\
              \x1b]133;A\x07$ c2\r\n\x1b]133;C\x07out2a\r\nout2b\r\n\x1b]133;D;2\x07\
              \x1b]133;A\x07$ ",
        );
        let s1 = app.menu_state_with_text_edit(false);
        assert!(s1.command_output_enabled);
        assert!(s1.prev_prompt_enabled);
        assert!(!s1.next_prompt_enabled, "at live bottom");

        // Focused egui text field disables all three so Cmd+Up/Down stay with text editing.
        let s_text = app.menu_state_with_text_edit(true);
        assert!(!s_text.command_output_enabled);
        assert!(!s_text.prev_prompt_enabled);
        assert!(!s_text.next_prompt_enabled);

        // Previous Prompt scrolls up; Next Prompt returns to live bottom.
        app.handle_menu_action(MenuAction::PreviousPrompt, false);
        assert!(app.tabs[0].terminal.scroll_offset() > 0);
        assert!(app.menu_state_with_text_edit(false).next_prompt_enabled);
        app.handle_menu_action(MenuAction::NextPrompt, false);
        assert_eq!(app.tabs[0].terminal.scroll_offset(), 0);

        // Select Command Output selects c2's two output lines.
        app.handle_menu_action(MenuAction::SelectCommandOutput, false);
        let sel = app.tabs[0].selection.expect("command output selected");
        let grid = app.tabs[0].terminal.grid();
        let text = crate::selection::extract_text(&sel, |g| {
            grid.global_line_cells(g).map(|row| {
                row.into_iter()
                    .map(|c| crate::selection::SelCell {
                        text: c.cluster(),
                        width: c.width,
                    })
                    .collect()
            })
        })
        .unwrap();
        assert_eq!(text, "out2a\nout2b");

        // Alt screen disables OSC 133 actions.
        app.tabs[0].terminal.feed(b"\x1b[?1049h");
        let s_alt = app.menu_state_with_text_edit(false);
        assert!(!s_alt.command_output_enabled);
        assert!(!s_alt.prev_prompt_enabled);
        assert!(!s_alt.next_prompt_enabled);
    }
}
