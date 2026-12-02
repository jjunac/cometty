//! Native macOS menu bar (`Cometty`, `Shell`, `Edit`, `View`, `Window`, `Help`).
//!
//! Policy, shortcut resolution, dynamic enablement, and action dispatch live in
//! [`crate::app::menu`] so they stay cross-platform and headless-testable. This
//! module is the thin macOS `muda` adapter that builds the native `NSMenu`
//! hierarchy, registers the system `Window` and `Help` menus, and applies
//! dirty-checked state diffs without touching AppKit on idle frames.
//!
//! Only macOS attaches a global menu today (`init_for_nsapp`); other platforms
//! keep keyboard shortcuts directly. Construction/install failures are
//! non-fatal: the app stays fully usable without the menu.

use std::collections::HashMap;

use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{
    AboutMetadata, CheckMenuItem, IconMenuItem, Menu, MenuId, MenuItem, PredefinedMenuItem, Submenu,
};

use crate::app::menu::{MenuAction, MenuKey, MenuShortcut, MenuShortcuts, MenuState};
use crate::pane_icon::PaneIcon;
use crate::theme::Theme;

/// Owned native menu bar. Must stay alive for the app lifetime: dropping it
/// unregisters the platform menu. Muda handles are main-thread only (`!Send`),
/// which is fine — [`crate::app::App`] never crosses threads (worker threads
/// only clone the winit event-loop proxy).
pub struct NativeMenu {
    menu: Menu,
    window_submenu: Submenu,
    help_submenu: Submenu,
    shortcuts: MenuShortcuts,
    actions: HashMap<MenuId, MenuAction>,
    last_state: Option<MenuState>,

    // Dynamic items updated by `apply_state`.
    check_updates: MenuItem,
    new_tab: MenuItem,
    duplicate_tab: MenuItem,
    toggle_background: MenuItem,
    peek_background: MenuItem,
    close_tab: MenuItem,
    split_right: IconMenuItem,
    split_down: IconMenuItem,
    zoom_pane: IconMenuItem,
    equalize_panes: IconMenuItem,
    close_other_tabs: MenuItem,
    close_tabs_to_right: MenuItem,
    cut: MenuItem,
    copy: MenuItem,
    paste: MenuItem,
    select_all: MenuItem,
    select_command_output: MenuItem,
    copy_command_output: MenuItem,
    copy_path: MenuItem,
    find: MenuItem,
    find_next: MenuItem,
    find_prev: MenuItem,
    clear_scrollback: MenuItem,
    themes: Vec<(&'static str, CheckMenuItem)>,
    zoom_in: MenuItem,
    zoom_out: MenuItem,
    zoom_reset: MenuItem,
    prev_prompt: MenuItem,
    next_prompt: MenuItem,
    scroll_to_top: MenuItem,
    scroll_to_bottom: MenuItem,
    prev_tab: MenuItem,
    next_tab: MenuItem,
    move_tab_left: MenuItem,
    move_tab_right: MenuItem,
}

impl NativeMenu {
    pub fn new(shortcuts: &MenuShortcuts) -> muda::Result<Self> {
        let menu = Menu::new();
        let mut actions = HashMap::new();

        // --- Cometty (App menu) ---
        let check_updates = menu_item(
            &mut actions,
            "cometty-check-updates",
            "Check for Updates…",
            true,
            None,
            MenuAction::CheckForUpdates,
        );
        let settings = MenuItem::with_id(
            "cometty-settings",
            "Settings…",
            true,
            Some(Accelerator::new(Some(Modifiers::SUPER), Code::Comma)),
        );
        actions.insert(settings.id().clone(), MenuAction::OpenSettings);
        // Custom Quit (never `PredefinedMenuItem::quit`, which invokes
        // `NSApplication::terminate:` directly without key-repeat filtering or
        // the close-confirmation guard). External `terminate:` paths (Dock Quit,
        // Cmd+Tab Q) are also intercepted by `platform::terminate`.
        let quit = MenuItem::with_id(
            "cometty-quit",
            "Quit Cometty",
            true,
            Some(Accelerator::new(Some(Modifiers::SUPER), Code::KeyQ)),
        );
        actions.insert(quit.id().clone(), MenuAction::Quit);

        let app_submenu = Submenu::new("Cometty", true);
        app_submenu.append_items(&[
            &PredefinedMenuItem::about(
                None,
                Some(AboutMetadata {
                    name: Some("Cometty".to_string()),
                    version: Some(env!("CARGO_PKG_VERSION").to_string()),
                    ..Default::default()
                }),
            ),
            &check_updates,
            &PredefinedMenuItem::separator(),
            &settings,
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::services(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;

        // --- Shell ---
        let new_tab = menu_item(
            &mut actions,
            "cometty-new-tab",
            "New Tab",
            true,
            shortcuts.new_tab,
            MenuAction::NewTab,
        );
        let duplicate_tab = menu_item(
            &mut actions,
            "cometty-duplicate-tab",
            "Duplicate Tab",
            true,
            None,
            MenuAction::DuplicateTab,
        );
        let toggle_background = menu_item(
            &mut actions,
            "cometty-toggle-background",
            "Send Tab to Background",
            true,
            shortcuts.toggle_background,
            MenuAction::ToggleBackgroundTab,
        );
        let peek_background = menu_item(
            &mut actions,
            "cometty-peek-background",
            "Peek Background Tab",
            false,
            shortcuts.peek_background,
            MenuAction::TogglePeekBackground,
        );
        let split_right = icon_menu_item(
            &mut actions,
            "cometty-split-right",
            "Split Pane Right",
            true,
            shortcuts.split_right,
            MenuAction::SplitRight,
            PaneIcon::SplitRight,
        );
        let split_down = icon_menu_item(
            &mut actions,
            "cometty-split-down",
            "Split Pane Down",
            true,
            shortcuts.split_down,
            MenuAction::SplitDown,
            PaneIcon::SplitDown,
        );
        let zoom_pane = icon_menu_item(
            &mut actions,
            "cometty-zoom-pane",
            "Zoom Pane",
            false,
            shortcuts.zoom_pane,
            MenuAction::TogglePaneZoom,
            PaneIcon::Zoom,
        );
        let equalize_panes = icon_menu_item(
            &mut actions,
            "cometty-equalize-panes",
            "Equalize Panes",
            false,
            shortcuts.equalize_panes,
            MenuAction::EqualizePanes,
            PaneIcon::Equalize,
        );
        // Custom Close Tab (never `PredefinedMenuItem::close_window`, which
        // wires Cmd+W to `performClose:` and closes the entire window). It
        // closes the focused pane first in a split tab ("Close Pane").
        let close_tab = menu_item(
            &mut actions,
            "cometty-close-tab",
            "Close Tab",
            true,
            shortcuts.close_tab,
            MenuAction::CloseTab,
        );
        let close_other_tabs = menu_item(
            &mut actions,
            "cometty-close-other-tabs",
            "Close Other Tabs",
            false,
            None,
            MenuAction::CloseOtherTabs,
        );
        let close_tabs_to_right = menu_item(
            &mut actions,
            "cometty-close-tabs-to-right",
            "Close Tabs to the Right",
            false,
            None,
            MenuAction::CloseTabsToRight,
        );
        let close_window = menu_item(
            &mut actions,
            "cometty-close-window",
            "Close Window",
            true,
            shortcuts.close_window,
            MenuAction::CloseWindow,
        );

        let shell_submenu = Submenu::new("Shell", true);
        shell_submenu.append_items(&[
            &new_tab,
            &duplicate_tab,
            &PredefinedMenuItem::separator(),
            &split_right,
            &split_down,
            &zoom_pane,
            &equalize_panes,
            &PredefinedMenuItem::separator(),
            &toggle_background,
            &peek_background,
            &PredefinedMenuItem::separator(),
            &close_tab,
            &close_other_tabs,
            &close_tabs_to_right,
            &close_window,
        ])?;

        // --- Edit ---
        let cut = menu_item(
            &mut actions,
            "cometty-cut",
            "Cut",
            false,
            shortcuts.cut,
            MenuAction::Cut,
        );
        let copy = menu_item(
            &mut actions,
            "cometty-copy",
            "Copy",
            false,
            shortcuts.copy,
            MenuAction::Copy,
        );
        let paste = menu_item(
            &mut actions,
            "cometty-paste",
            "Paste",
            true,
            shortcuts.paste,
            MenuAction::Paste,
        );
        let select_all = menu_item(
            &mut actions,
            "cometty-select-all",
            "Select All",
            true,
            shortcuts.select_all,
            MenuAction::SelectAll,
        );
        let select_command_output = menu_item(
            &mut actions,
            "cometty-select-command-output",
            "Select Command Output",
            false,
            shortcuts.select_command_output,
            MenuAction::SelectCommandOutput,
        );
        let copy_command_output = menu_item(
            &mut actions,
            "cometty-copy-command-output",
            "Copy Command Output",
            false,
            shortcuts.copy_command_output,
            MenuAction::CopyCommandOutput,
        );
        let copy_path = menu_item(
            &mut actions,
            "cometty-copy-path",
            "Copy Path",
            false,
            None,
            MenuAction::CopyPath,
        );
        let find = menu_item(
            &mut actions,
            "cometty-find",
            "Find…",
            true,
            shortcuts.find,
            MenuAction::Find,
        );
        let find_next = menu_item(
            &mut actions,
            "cometty-find-next",
            "Find Next",
            false,
            shortcuts.find_next,
            MenuAction::FindNext,
        );
        let find_prev = menu_item(
            &mut actions,
            "cometty-find-prev",
            "Find Previous",
            false,
            shortcuts.find_prev,
            MenuAction::FindPrevious,
        );
        let find_submenu = Submenu::with_items("Find", true, &[&find, &find_next, &find_prev])?;
        let clear_scrollback = menu_item(
            &mut actions,
            "cometty-clear-scrollback",
            "Clear Scrollback",
            false,
            shortcuts.clear_scrollback,
            MenuAction::ClearScrollback,
        );

        let edit_submenu = Submenu::new("Edit", true);
        edit_submenu.append_items(&[
            &cut,
            &copy,
            &paste,
            &select_all,
            &PredefinedMenuItem::separator(),
            &select_command_output,
            &copy_command_output,
            &copy_path,
            &PredefinedMenuItem::separator(),
            &find_submenu,
            &PredefinedMenuItem::separator(),
            &clear_scrollback,
        ])?;

        // --- View ---
        let theme_submenu = Submenu::new("Theme", true);
        let built_in_themes = Theme::all();
        let mut themes = Vec::with_capacity(built_in_themes.len());
        for theme in built_in_themes {
            let entry = CheckMenuItem::with_id(
                format!("cometty-theme-{}", theme.name),
                theme.label,
                true,
                false,
                None,
            );
            actions.insert(entry.id().clone(), MenuAction::SelectTheme(theme.name));
            theme_submenu.append(&entry)?;
            themes.push((theme.name, entry));
        }
        let zoom_in = menu_item(
            &mut actions,
            "cometty-zoom-in",
            "Zoom In",
            true,
            shortcuts.zoom_in,
            MenuAction::ZoomIn,
        );
        let zoom_out = menu_item(
            &mut actions,
            "cometty-zoom-out",
            "Zoom Out",
            true,
            shortcuts.zoom_out,
            MenuAction::ZoomOut,
        );
        let zoom_reset = menu_item(
            &mut actions,
            "cometty-zoom-reset",
            "Actual Size",
            false,
            shortcuts.zoom_reset,
            MenuAction::ZoomReset,
        );
        let prev_prompt = menu_item(
            &mut actions,
            "cometty-prev-prompt",
            "Previous Prompt",
            false,
            shortcuts.prev_prompt,
            MenuAction::PreviousPrompt,
        );
        let next_prompt = menu_item(
            &mut actions,
            "cometty-next-prompt",
            "Next Prompt",
            false,
            shortcuts.next_prompt,
            MenuAction::NextPrompt,
        );
        let scroll_to_top = menu_item(
            &mut actions,
            "cometty-scroll-top",
            "Scroll to Top",
            false,
            None,
            MenuAction::ScrollToTop,
        );
        let scroll_to_bottom = menu_item(
            &mut actions,
            "cometty-scroll-bottom",
            "Scroll to Bottom",
            false,
            None,
            MenuAction::ScrollToBottom,
        );

        let view_submenu = Submenu::new("View", true);
        view_submenu.append_items(&[
            &theme_submenu,
            &PredefinedMenuItem::separator(),
            &zoom_in,
            &zoom_out,
            &zoom_reset,
            &PredefinedMenuItem::separator(),
            &prev_prompt,
            &next_prompt,
            &scroll_to_top,
            &scroll_to_bottom,
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::fullscreen(None),
        ])?;

        // --- Window ---
        // No muda accelerators on Next/Previous Tab: muda 0.19 maps `Code::Tab`
        // to `"⇥"` instead of `"\t"` on macOS. `Ctrl+Tab` / `Ctrl+Shift+Tab`
        // continue to be handled by `app::keyboard`.
        let prev_tab = menu_item(
            &mut actions,
            "cometty-prev-tab",
            "Show Previous Tab",
            false,
            None,
            MenuAction::PreviousTab,
        );
        let next_tab = menu_item(
            &mut actions,
            "cometty-next-tab",
            "Show Next Tab",
            false,
            None,
            MenuAction::NextTab,
        );
        let move_tab_left = menu_item(
            &mut actions,
            "cometty-move-tab-left",
            "Move Tab Left",
            false,
            None,
            MenuAction::MoveTabLeft,
        );
        let move_tab_right = menu_item(
            &mut actions,
            "cometty-move-tab-right",
            "Move Tab Right",
            false,
            None,
            MenuAction::MoveTabRight,
        );

        let window_submenu = Submenu::new("Window", true);
        window_submenu.append_items(&[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::maximize(None),
            &PredefinedMenuItem::separator(),
            &prev_tab,
            &next_tab,
            &move_tab_left,
            &move_tab_right,
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::bring_all_to_front(None),
        ])?;

        // --- Help ---
        let logs = MenuItem::with_id(
            "cometty-logs",
            "Logs…",
            true,
            Some(Accelerator::new(
                Some(Modifiers::SUPER | Modifiers::SHIFT),
                Code::KeyL,
            )),
        );
        actions.insert(logs.id().clone(), MenuAction::OpenLogs);
        let whats_new = menu_item(
            &mut actions,
            "cometty-help-whats-new",
            "What's New…",
            true,
            None,
            MenuAction::OpenWhatsNew,
        );
        let open_docs = menu_item(
            &mut actions,
            "cometty-help-docs",
            "Cometty User Guide",
            true,
            None,
            MenuAction::OpenDocs,
        );
        let open_releases = menu_item(
            &mut actions,
            "cometty-help-releases",
            "View Releases",
            true,
            None,
            MenuAction::OpenReleases,
        );
        let report_issue = menu_item(
            &mut actions,
            "cometty-help-issue",
            "Report an Issue…",
            true,
            None,
            MenuAction::ReportIssue,
        );

        let help_submenu = Submenu::new("Help", true);
        help_submenu.append_items(&[
            &logs,
            &whats_new,
            &PredefinedMenuItem::separator(),
            &open_docs,
            &open_releases,
            &report_issue,
        ])?;

        menu.append_items(&[
            &app_submenu,
            &shell_submenu,
            &edit_submenu,
            &view_submenu,
            &window_submenu,
            &help_submenu,
        ])?;

        Ok(Self {
            menu,
            window_submenu,
            help_submenu,
            shortcuts: shortcuts.clone(),
            actions,
            last_state: None,
            check_updates,
            new_tab,
            duplicate_tab,
            toggle_background,
            peek_background,
            close_tab,
            split_right,
            split_down,
            zoom_pane,
            equalize_panes,
            close_other_tabs,
            close_tabs_to_right,
            cut,
            copy,
            paste,
            select_all,
            select_command_output,
            copy_command_output,
            copy_path,
            find,
            find_next,
            find_prev,
            clear_scrollback,
            themes,
            zoom_in,
            zoom_out,
            zoom_reset,
            prev_prompt,
            next_prompt,
            scroll_to_top,
            scroll_to_bottom,
            prev_tab,
            next_tab,
            move_tab_left,
            move_tab_right,
        })
    }

    /// Attach to the macOS menu bar and register the native `Window` and `Help`
    /// submenus. Main thread only. Must run after winit's event-loop startup
    /// (e.g. from `resumed`): winit installs its own default menu first, which
    /// would clobber an earlier install.
    pub fn install(&self) {
        self.menu.init_for_nsapp();
        self.window_submenu.set_as_windows_menu_for_nsapp();
        self.help_submenu.set_as_help_menu_for_nsapp();
        mark_icons_as_templates();
    }

    pub fn shortcuts(&self) -> &MenuShortcuts {
        &self.shortcuts
    }

    pub fn action_for(&self, id: &MenuId) -> Option<MenuAction> {
        self.actions.get(id).copied()
    }

    /// Push only changed item states to AppKit. When `force` is false and
    /// `next` matches the last applied state, this does nothing (idle frames
    /// never touch AppKit). Pass `force = true` after a `SelectTheme` click to
    /// counter `muda`'s automatic checkmark toggle on `CheckMenuItem`.
    pub fn apply_state(&mut self, next: &MenuState, force: bool) {
        let prev = if force {
            None
        } else {
            self.last_state.as_ref()
        };
        if prev == Some(next) {
            return;
        }
        sync_enabled(
            &self.check_updates,
            prev.map(|p| p.check_updates_enabled),
            next.check_updates_enabled,
        );
        sync_enabled(
            &self.new_tab,
            prev.map(|p| p.new_tab_enabled),
            next.new_tab_enabled,
        );
        sync_enabled(
            &self.duplicate_tab,
            prev.map(|p| p.duplicate_tab_enabled),
            next.duplicate_tab_enabled,
        );
        sync_enabled(
            &self.toggle_background,
            prev.map(|p| p.toggle_background_enabled),
            next.toggle_background_enabled,
        );
        if prev.map(|p| p.toggle_background_title) != Some(next.toggle_background_title) {
            self.toggle_background
                .set_text(next.toggle_background_title);
        }
        sync_enabled(
            &self.peek_background,
            prev.map(|p| p.peek_background_enabled),
            next.peek_background_enabled,
        );
        if prev.map(|p| p.peek_background_title) != Some(next.peek_background_title) {
            self.peek_background.set_text(next.peek_background_title);
        }
        sync_enabled(
            &self.close_tab,
            prev.map(|p| p.close_tab_enabled),
            next.close_tab_enabled,
        );
        if prev.map(|p| p.close_tab_title) != Some(next.close_tab_title) {
            self.close_tab.set_text(next.close_tab_title);
        }
        sync_icon_enabled(
            &self.split_right,
            prev.map(|p| p.split_enabled),
            next.split_enabled,
        );
        sync_icon_enabled(
            &self.split_down,
            prev.map(|p| p.split_enabled),
            next.split_enabled,
        );
        sync_icon_enabled(
            &self.zoom_pane,
            prev.map(|p| p.zoom_pane_enabled),
            next.zoom_pane_enabled,
        );
        if prev.map(|p| p.zoom_pane_title) != Some(next.zoom_pane_title) {
            self.zoom_pane.set_text(next.zoom_pane_title);
        }
        sync_icon_enabled(
            &self.equalize_panes,
            prev.map(|p| p.equalize_panes_enabled),
            next.equalize_panes_enabled,
        );
        sync_enabled(
            &self.close_other_tabs,
            prev.map(|p| p.close_other_tabs_enabled),
            next.close_other_tabs_enabled,
        );
        sync_enabled(
            &self.close_tabs_to_right,
            prev.map(|p| p.close_tabs_to_right_enabled),
            next.close_tabs_to_right_enabled,
        );
        sync_enabled(&self.cut, prev.map(|p| p.cut_enabled), next.cut_enabled);
        sync_enabled(&self.copy, prev.map(|p| p.copy_enabled), next.copy_enabled);
        sync_enabled(
            &self.paste,
            prev.map(|p| p.paste_enabled),
            next.paste_enabled,
        );
        sync_enabled(
            &self.select_all,
            prev.map(|p| p.select_all_enabled),
            next.select_all_enabled,
        );
        sync_enabled(
            &self.select_command_output,
            prev.map(|p| p.command_output_enabled),
            next.command_output_enabled,
        );
        sync_enabled(
            &self.copy_command_output,
            prev.map(|p| p.command_output_enabled),
            next.command_output_enabled,
        );
        sync_enabled(
            &self.copy_path,
            prev.map(|p| p.copy_path_enabled),
            next.copy_path_enabled,
        );
        sync_enabled(&self.find, prev.map(|p| p.find_enabled), next.find_enabled);
        sync_enabled(
            &self.find_next,
            prev.map(|p| p.find_step_enabled),
            next.find_step_enabled,
        );
        sync_enabled(
            &self.find_prev,
            prev.map(|p| p.find_step_enabled),
            next.find_step_enabled,
        );
        sync_enabled(
            &self.clear_scrollback,
            prev.map(|p| p.clear_scrollback_enabled),
            next.clear_scrollback_enabled,
        );
        let theme_enabled_changed = prev.map(|p| p.theme_enabled) != Some(next.theme_enabled);
        let theme_active_changed = prev.map(|p| p.active_theme) != Some(next.active_theme);
        if theme_enabled_changed || theme_active_changed {
            for (name, item) in &self.themes {
                if theme_enabled_changed {
                    item.set_enabled(next.theme_enabled);
                }
                if theme_active_changed {
                    item.set_checked(*name == next.active_theme);
                }
            }
        }
        sync_enabled(
            &self.zoom_in,
            prev.map(|p| p.zoom_in_enabled),
            next.zoom_in_enabled,
        );
        sync_enabled(
            &self.zoom_out,
            prev.map(|p| p.zoom_out_enabled),
            next.zoom_out_enabled,
        );
        sync_enabled(
            &self.zoom_reset,
            prev.map(|p| p.zoom_reset_enabled),
            next.zoom_reset_enabled,
        );
        sync_enabled(
            &self.prev_prompt,
            prev.map(|p| p.prev_prompt_enabled),
            next.prev_prompt_enabled,
        );
        sync_enabled(
            &self.next_prompt,
            prev.map(|p| p.next_prompt_enabled),
            next.next_prompt_enabled,
        );
        sync_enabled(
            &self.scroll_to_top,
            prev.map(|p| p.scroll_to_top_enabled),
            next.scroll_to_top_enabled,
        );
        sync_enabled(
            &self.scroll_to_bottom,
            prev.map(|p| p.scroll_to_bottom_enabled),
            next.scroll_to_bottom_enabled,
        );
        sync_enabled(
            &self.prev_tab,
            prev.map(|p| p.switch_tab_enabled),
            next.switch_tab_enabled,
        );
        sync_enabled(
            &self.next_tab,
            prev.map(|p| p.switch_tab_enabled),
            next.switch_tab_enabled,
        );
        sync_enabled(
            &self.move_tab_left,
            prev.map(|p| p.move_tab_left_enabled),
            next.move_tab_left_enabled,
        );
        sync_enabled(
            &self.move_tab_right,
            prev.map(|p| p.move_tab_right_enabled),
            next.move_tab_right_enabled,
        );
        self.last_state = Some(next.clone());
    }
}

/// True when the macOS event currently firing a menu action is a keyboard
/// auto-repeat (`KeyDown` with `isARepeat`). Checking `NSEventType::KeyDown`
/// first is required: calling `isARepeat` on non-key events (mouse clicks)
/// raises an Objective-C `NSInternalInconsistencyException`.
pub fn current_event_is_key_repeat() -> bool {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return false;
    };
    objc2_app_kit::NSApplication::sharedApplication(mtm)
        .currentEvent()
        .is_some_and(|ev| ev.r#type() == objc2_app_kit::NSEventType::KeyDown && ev.isARepeat())
}

fn menu_item(
    actions: &mut HashMap<MenuId, MenuAction>,
    id: &str,
    title: &str,
    enabled: bool,
    shortcut: Option<MenuShortcut>,
    action: MenuAction,
) -> MenuItem {
    let entry = MenuItem::with_id(id, title, enabled, to_accelerator(shortcut));
    actions.insert(entry.id().clone(), action);
    entry
}

/// `muda` hands AppKit plain (non-template) images, which would stay black on
/// a dark menu. Flag every menu item image as a template so macOS tints it for
/// the current appearance, like the system's own menu glyphs. No-op off the
/// main thread or before the main menu exists.
fn mark_icons_as_templates() {
    fn walk(menu: &objc2_app_kit::NSMenu) {
        for item in menu.itemArray() {
            if let Some(image) = item.image() {
                image.setTemplate(true);
            }
            if let Some(submenu) = item.submenu() {
                walk(&submenu);
            }
        }
    }
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    if let Some(main) = objc2_app_kit::NSApplication::sharedApplication(mtm).mainMenu() {
        walk(&main);
    }
}

/// Pane-group item with a template glyph (see [`mark_icons_as_templates`]).
fn icon_menu_item(
    actions: &mut HashMap<MenuId, MenuAction>,
    id: &str,
    title: &str,
    enabled: bool,
    shortcut: Option<MenuShortcut>,
    action: MenuAction,
    icon: PaneIcon,
) -> IconMenuItem {
    // 2x of a 16pt glyph, so Retina menus stay sharp.
    const PX: u32 = 32;
    let icon = muda::Icon::from_rgba(icon.rasterize(PX), PX, PX).ok();
    let entry = IconMenuItem::with_id(id, title, enabled, icon, to_accelerator(shortcut));
    actions.insert(entry.id().clone(), action);
    entry
}

fn sync_icon_enabled(item: &IconMenuItem, prev: Option<bool>, next: bool) {
    if prev != Some(next) {
        item.set_enabled(next);
    }
}

fn sync_enabled(item: &MenuItem, prev: Option<bool>, next: bool) {
    if prev != Some(next) {
        item.set_enabled(next);
    }
}

fn to_accelerator(shortcut: Option<MenuShortcut>) -> Option<Accelerator> {
    let shortcut = shortcut?;
    let code = match shortcut.key {
        MenuKey::Char(ch) => code_for_char(ch)?,
        MenuKey::ArrowUp => Code::ArrowUp,
        MenuKey::ArrowDown => Code::ArrowDown,
        MenuKey::Enter => Code::Enter,
    };
    let mods = if shortcut.shift {
        Modifiers::SUPER | Modifiers::SHIFT
    } else {
        Modifiers::SUPER
    };
    Some(Accelerator::new(Some(mods), code))
}

fn code_for_char(ch: char) -> Option<Code> {
    Some(match ch.to_ascii_lowercase() {
        'a' => Code::KeyA,
        'b' => Code::KeyB,
        'c' => Code::KeyC,
        'd' => Code::KeyD,
        'e' => Code::KeyE,
        'f' => Code::KeyF,
        'g' => Code::KeyG,
        'h' => Code::KeyH,
        'i' => Code::KeyI,
        'j' => Code::KeyJ,
        'k' => Code::KeyK,
        'l' => Code::KeyL,
        'm' => Code::KeyM,
        'n' => Code::KeyN,
        'o' => Code::KeyO,
        'p' => Code::KeyP,
        'q' => Code::KeyQ,
        'r' => Code::KeyR,
        's' => Code::KeyS,
        't' => Code::KeyT,
        'u' => Code::KeyU,
        'v' => Code::KeyV,
        'w' => Code::KeyW,
        'x' => Code::KeyX,
        'y' => Code::KeyY,
        'z' => Code::KeyZ,
        '0' => Code::Digit0,
        '1' => Code::Digit1,
        '2' => Code::Digit2,
        '3' => Code::Digit3,
        '4' => Code::Digit4,
        '5' => Code::Digit5,
        '6' => Code::Digit6,
        '7' => Code::Digit7,
        '8' => Code::Digit8,
        '9' => Code::Digit9,
        '+' => Code::NumpadAdd,
        '-' => Code::Minus,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_for_char_maps_alphanumeric_keys() {
        assert_eq!(code_for_char('a'), Some(Code::KeyA));
        assert_eq!(code_for_char('Z'), Some(Code::KeyZ));
        assert_eq!(code_for_char('0'), Some(Code::Digit0));
        assert_eq!(code_for_char('9'), Some(Code::Digit9));
        assert_eq!(code_for_char('+'), Some(Code::NumpadAdd));
        assert_eq!(code_for_char('-'), Some(Code::Minus));
        assert_eq!(code_for_char(','), None);
    }

    #[test]
    fn to_accelerator_encodes_super_and_shift() {
        let plain = to_accelerator(Some(MenuShortcut::char(false, 'k'))).unwrap();
        assert_eq!(plain, Accelerator::new(Some(Modifiers::SUPER), Code::KeyK));

        let shifted = to_accelerator(Some(MenuShortcut::char(true, 'w'))).unwrap();
        assert_eq!(
            shifted,
            Accelerator::new(Some(Modifiers::SUPER | Modifiers::SHIFT), Code::KeyW)
        );
        let up = to_accelerator(Some(MenuShortcut {
            shift: false,
            key: MenuKey::ArrowUp,
        }))
        .unwrap();
        assert_eq!(up, Accelerator::new(Some(Modifiers::SUPER), Code::ArrowUp));
        let down = to_accelerator(Some(MenuShortcut {
            shift: false,
            key: MenuKey::ArrowDown,
        }))
        .unwrap();
        assert_eq!(
            down,
            Accelerator::new(Some(Modifiers::SUPER), Code::ArrowDown)
        );
        assert_eq!(to_accelerator(None), None);
    }
}
