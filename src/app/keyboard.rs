//! Keyboard handling (copy/paste shortcuts, tab open/close, local scroll, PTY send).

use winit::event::ElementState;
use winit::keyboard::{Key, NamedKey};

#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "netbsd",
    target_os = "openbsd"
))]
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

use super::App;

/// Outcome of handling one keyboard event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyOutcome {
    Continue,
    /// Exit the event loop (e.g. closing the last tab, or confirming Quit /
    /// Close Window via Enter).
    Exit,
}

/// Pure policy behind [`App::terminal_owns_keyboard`]: keystrokes belong
/// to the terminal unless the settings panel or close-confirmation modal is
/// open (either swallows all), the find bar is waiting for focus, or an egui
/// text field has focus. Free function so it is unit-testable without an `App`.
pub(crate) fn terminal_owns_keyboard_for(
    settings_open: bool,
    confirm_open: bool,
    search_focus_pending: bool,
    text_edit_focused: bool,
) -> bool {
    !settings_open && !confirm_open && !search_focus_pending && !text_edit_focused
}

impl App {
    /// True when keystrokes belong to the terminal, not egui chrome.
    pub(crate) fn terminal_owns_keyboard(&self) -> bool {
        terminal_owns_keyboard_for(
            self.settings.open,
            self.confirm_close.is_some(),
            self.search_focus_pending(),
            self.renderer
                .as_ref()
                .is_some_and(|r| r.text_edit_focused()),
        )
    }

    /// Testable seam for keyboard input while the close-confirmation modal is
    /// open: non-repeat `Enter` confirms, `Escape` cancels only the modal
    /// (preserving Settings underneath if open), and every other key is
    /// swallowed so nothing leaks to the shell or underlying panels.
    pub(crate) fn handle_confirm_key(
        &mut self,
        logical_key: &Key,
        state: ElementState,
        repeat: bool,
    ) -> KeyOutcome {
        if state == ElementState::Pressed && !repeat {
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.cancel_pending_close();
                }
                Key::Named(NamedKey::Enter) if self.confirm_pending_close() => {
                    return KeyOutcome::Exit;
                }
                _ => {}
            }
        }
        KeyOutcome::Continue
    }

    /// Dead-key / IME commits (e.g. `~ ' " \`` on macOS US-Intl) arrive
    /// as `WindowEvent::Ime::Commit`, not `KeyboardInput`. egui also sees
    /// the event, so only forward to the PTY when the terminal owns the
    /// keyboard; otherwise the focused text field keeps it.
    pub(crate) fn on_ime(&mut self, ime: &winit::event::Ime) {
        let winit::event::Ime::Commit(text) = ime else {
            return;
        };
        if text.is_empty() || !self.terminal_owns_keyboard() {
            return;
        }
        let accepted = self
            .active_tab()
            .is_some_and(|tab| tab.pty.write(text.as_bytes().to_vec()));
        if accepted {
            self.accept_input_feedback(true);
        }
    }

    /// Dispatch a keyboard event. Returns [`KeyOutcome::Exit`] when a close/quit
    /// action requests terminating the event loop.
    pub(crate) fn on_keyboard(
        &mut self,
        event: &winit::event::KeyEvent,
        egui_consumed: bool,
    ) -> KeyOutcome {
        // Close confirmation modal owns every key (above Settings, Logs, search,
        // and PTY) until confirmed with Enter or cancelled with Escape.
        if self.confirm_close.is_some() {
            return self.handle_confirm_key(&event.logical_key, event.state, event.repeat);
        }
        // A strip drag owns Escape before panels/search/the PTY. `main` also
        // withholds it from egui so a focused query is not closed as a side effect.
        if event.state == ElementState::Pressed
            && event.logical_key == Key::Named(NamedKey::Escape)
            && self.cancel_tab_drag()
        {
            return KeyOutcome::Continue;
        }
        // Settings toggle works whether or not the panel is open, and takes
        // precedence over egui + terminal so the combo never reaches the PTY.
        if event.state == ElementState::Pressed
            && crate::app::settings::is_settings_toggle(&event.logical_key, &self.modifiers)
        {
            self.cancel_tab_drag();
            self.bg_popover_open = false;
            self.tab_menu = None;
            self.tab_hover.dismiss(false);
            if !self.settings.open
                && let Some(r) = self.renderer.as_mut()
            {
                r.surrender_egui_focus();
            }
            self.settings.toggle();
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
            return KeyOutcome::Continue;
        }
        // Log panel toggle: same precedence as Settings, so the combo
        // works while the settings panel is open too.
        if event.state == ElementState::Pressed
            && crate::app::logs::is_logs_toggle(&event.logical_key, &self.modifiers)
        {
            self.cancel_tab_drag();
            self.bg_popover_open = false;
            self.tab_menu = None;
            self.tab_hover.dismiss(false);
            self.logs.toggle();
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
            return KeyOutcome::Continue;
        }
        // Panel-first: while open, everything except the toggle (above) and
        // Esc-to-close goes to the egui panel, never the shell. Esc closes.
        if self.settings.open {
            if event.state == ElementState::Pressed
                && event.logical_key == Key::Named(NamedKey::Escape)
            {
                self.settings.close();
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            return KeyOutcome::Continue;
        }
        // Session-only font zoom (`Cmd`/`Ctrl` + `+`/`=`/`-`/`0`). Placed after
        // the settings guard and before egui consumption so zoom works even
        // while the find bar or logs filter has focus, matching macOS NSMenu.
        if event.state == ElementState::Pressed
            && let Some(action) = crate::input::zoom_shortcut(
                &event.logical_key,
                event.physical_key,
                &self.modifiers,
                &self.config.input,
            )
        {
            self.apply_zoom(action);
            return KeyOutcome::Continue;
        }
        // Find bar: the configured search shortcut (Cmd+F on macOS, Ctrl+F
        // elsewhere) opens it (or re-focuses an open bar). Placed
        // after the settings early-return so the dialog keeps the combo.
        if event.state == ElementState::Pressed
            && crate::app::search::is_search_toggle(
                &event.logical_key,
                &self.modifiers,
                &self.config.input,
            )
        {
            self.focus_search();
            return KeyOutcome::Continue;
        }
        // The tab context menu and background-tray popover are app chrome with
        // no text field: Escape closes them before search/PTY handling.
        if (self.tab_menu.is_some() || self.bg_popover_open)
            && event.state == ElementState::Pressed
            && event.logical_key == Key::Named(NamedKey::Escape)
        {
            self.tab_menu = None;
            self.bg_popover_open = false;
            self.tab_hover.dismiss(false);
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
            return KeyOutcome::Continue;
        }
        // While the bar is open: Esc closes; Enter / Shift+Enter and
        // F3 / Shift+F3 walk the matches. All other keys go to the focused
        // egui field (egui's `consumed` flag below) — or to the shell if the
        // pointer moved back to the grid, matching the log panel. Text
        // typed before the field has focus (same frame as the open) is
        // swallowed, not sent to the shell.
        if self.search_open() && event.state == ElementState::Pressed {
            match &event.logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.close_search();
                    return KeyOutcome::Continue;
                }
                Key::Named(NamedKey::Enter) | Key::Named(NamedKey::F3) => {
                    self.step_search(!self.modifiers.shift_key());
                    return KeyOutcome::Continue;
                }
                Key::Character(s)
                    if s.eq_ignore_ascii_case("g")
                        && self.modifiers.super_key()
                        && !self.modifiers.control_key()
                        && !self.modifiers.alt_key() =>
                {
                    let shortcuts = super::menu::MenuShortcuts::from_input(&self.config.input);
                    let forward = !self.modifiers.shift_key();
                    let owns = if forward {
                        shortcuts.find_next.is_some()
                    } else {
                        shortcuts.find_prev.is_some()
                    };
                    if owns {
                        self.step_search(forward);
                        return KeyOutcome::Continue;
                    }
                }
                Key::Character(_)
                | Key::Named(NamedKey::Backspace | NamedKey::Delete | NamedKey::Space)
                    if self.search_focus_pending() =>
                {
                    return KeyOutcome::Continue;
                }
                _ => {}
            }
        }
        if egui_consumed {
            return KeyOutcome::Continue;
        }
        // Explicit copy/paste never reaches the PTY.
        if event.state == ElementState::Pressed {
            // Pane commands never reach the PTY either. Splits, zoom, and
            // equalize ignore key repeat so a held combo cannot cascade.
            if let Some(command) =
                crate::input::pane_shortcut(&event.logical_key, &self.modifiers, &self.config.input)
                && (command.needs_split() || self.active_tab_is_split())
            {
                if !(event.repeat && command.ignores_repeat()) {
                    self.run_pane_command(command);
                }
                return KeyOutcome::Continue;
            }
            if crate::input::is_background_tab_shortcut(
                &event.logical_key,
                &self.modifiers,
                &self.config.input,
            ) {
                self.toggle_background_tab();
                return KeyOutcome::Continue;
            }
            if crate::input::is_peek_background_shortcut(
                &event.logical_key,
                &self.modifiers,
                &self.config.input,
            ) {
                self.toggle_peek_background();
                return KeyOutcome::Continue;
            }
            if crate::input::is_copy_shortcut(
                &event.logical_key,
                &self.modifiers,
                &self.config.input,
            ) {
                self.copy_selection();
                return KeyOutcome::Continue;
            }
            if crate::input::is_paste_shortcut(
                &event.logical_key,
                &self.modifiers,
                &self.config.input,
            ) {
                self.paste_from_clipboard();
                return KeyOutcome::Continue;
            }
            // New tab never reaches the PTY either.
            if crate::input::is_new_tab_shortcut(
                &event.logical_key,
                &self.modifiers,
                &self.config.input,
            ) {
                self.spawn_tab_for_window();
                return KeyOutcome::Continue;
            }
            // Close current tab never reaches the PTY either. Ignore key repeat
            // so holding the combo cannot cascade across multiple tabs.
            if crate::input::is_close_tab_shortcut(
                &event.logical_key,
                &self.modifiers,
                &self.config.input,
            ) {
                if !event.repeat && self.request_close_active_pane() {
                    return KeyOutcome::Exit;
                }
                return KeyOutcome::Continue;
            }
            // Tab switching never reaches the PTY: Ctrl/Super+Tab cycles
            // (Shift = back), Super+1..9 jumps directly.
            #[cfg(any(
                target_os = "windows",
                target_os = "macos",
                target_os = "linux",
                target_os = "freebsd",
                target_os = "dragonfly",
                target_os = "netbsd",
                target_os = "openbsd"
            ))]
            let without = event.key_without_modifiers();
            #[cfg(not(any(
                target_os = "windows",
                target_os = "macos",
                target_os = "linux",
                target_os = "freebsd",
                target_os = "dragonfly",
                target_os = "netbsd",
                target_os = "openbsd"
            )))]
            let without = event.logical_key.clone();
            if let Some(index) = crate::input::tab_direct_index(
                &event.logical_key,
                &without,
                &self.modifiers,
                &self.config.input,
            ) {
                self.switch_foreground_tab(index);
                return KeyOutcome::Continue;
            }
            if crate::input::is_tab_switch_shortcut(
                &event.logical_key,
                &self.modifiers,
                &self.config.input,
            ) {
                self.switch_relative(crate::input::tab_switch_delta(&self.modifiers));
                return KeyOutcome::Continue;
            }
            // Prompt-to-prompt jumping (`OSC 133`, primary screen only; on alt
            // screen `Ctrl+Shift+Up/Down` passes through to the TUI).
            if !self
                .active_tab()
                .is_some_and(|t| t.terminal.grid().is_alt())
                && let Some(dir) = crate::input::prompt_jump_shortcut(
                    &event.logical_key,
                    &self.modifiers,
                    &self.config.input,
                )
            {
                match dir {
                    crate::input::PromptJump::Prev => {
                        self.jump_prev_prompt();
                    }
                    crate::input::PromptJump::Next => {
                        self.jump_next_prompt();
                    }
                }
                return KeyOutcome::Continue;
            }
            // Secondary Super-only menu fallbacks (checked after `[input]` so
            // user-configured shortcuts always win). `Ctrl+K` / `Ctrl+A` stay
            // free for shell readline.
            if self.modifiers.super_key()
                && !self.modifiers.control_key()
                && !self.modifiers.alt_key()
                && !self.modifiers.shift_key()
                && let Key::Character(s) = &event.logical_key
            {
                if s.eq_ignore_ascii_case("k") {
                    self.clear_active_scrollback();
                    return KeyOutcome::Continue;
                }
                if s.eq_ignore_ascii_case("a") {
                    self.select_all();
                    return KeyOutcome::Continue;
                }
            }
            // Secondary Super+Shift menu fallbacks for OSC 133 command output
            // (`Cmd+Shift+A` / `Cmd+Shift+C` on macOS, `Super+Shift+A/C` on
            // Linux), yielding to any colliding user `[input]` shortcut.
            if self.modifiers.super_key()
                && self.modifiers.shift_key()
                && !self.modifiers.control_key()
                && !self.modifiers.alt_key()
                && let Key::Character(s) = &event.logical_key
            {
                let shortcuts = super::menu::MenuShortcuts::from_input(&self.config.input);
                if s.eq_ignore_ascii_case("a") && shortcuts.select_command_output.is_some() {
                    self.select_command_output();
                    return KeyOutcome::Continue;
                }
                if s.eq_ignore_ascii_case("c") && shortcuts.copy_command_output.is_some() {
                    self.copy_command_output();
                    return KeyOutcome::Continue;
                }
            }
        }
        // Shift+PgUp/PgDn/Home/End scrolls locally instead of sending to the PTY.
        // Only plain Shift (no Ctrl/Alt/Super) scrolls; e.g. Ctrl+Shift+PgUp
        // still goes to the PTY as `ESC[5;6~`.
        if event.state == ElementState::Pressed
            && self.config.input.shift_page_scroll
            && self.modifiers.shift_key()
            && !self.modifiers.control_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
            && let Key::Named(named) = &event.logical_key
        {
            let handled = match named {
                NamedKey::PageUp => {
                    let page = self
                        .active_tab()
                        .map(|t| t.terminal.rows().saturating_sub(1).max(1) as isize)
                        .unwrap_or(1);
                    self.scroll_terminal(page);
                    true
                }
                NamedKey::PageDown => {
                    let page = self
                        .active_tab()
                        .map(|t| t.terminal.rows().saturating_sub(1).max(1) as isize)
                        .unwrap_or(1);
                    self.scroll_terminal(-page);
                    true
                }
                NamedKey::Home => {
                    self.scroll_active_to_top();
                    true
                }
                NamedKey::End => {
                    self.scroll_active_to_bottom();
                    true
                }
                _ => false,
            };
            if handled {
                return KeyOutcome::Continue;
            }
        }
        // Regular keys go to the active tab's PTY.
        let wrote_to_pty = if event.state == ElementState::Pressed
            && let Some(tab) = self.active_tab()
        {
            let cursor_app = tab.terminal.cursor_app_mode();
            let keypad_app = tab.terminal.keypad_app_mode();
            if let Some(bytes) = crate::input::key_to_bytes(
                event,
                &self.modifiers,
                cursor_app,
                keypad_app,
                &self.config.input,
            ) {
                tab.pty.write(bytes)
            } else {
                false
            }
        } else {
            false
        };
        if wrote_to_pty {
            // This is input-to-first-output for THIS tab, not proof that
            // arbitrary shell output is an echo of this particular key.
            self.accept_input_feedback(true);
        }
        KeyOutcome::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::{KeyOutcome, terminal_owns_keyboard_for};
    use crate::app::{App, AppStartup, Tab};
    use crate::config::Config;
    use crate::logbuf::LogBuffer;
    use crate::term::Terminal;
    use crate::theme::Theme;
    use std::sync::{Arc, Mutex};
    use winit::event::ElementState;
    use winit::keyboard::{Key, NamedKey};

    #[test]
    fn keyboard_ownership_follows_panels_confirm_modal_and_text_focus() {
        // Pure terminal: Tab/IME belong to the PTY.
        assert!(terminal_owns_keyboard_for(false, false, false, false));
        // Settings panel swallows everything, even unfocused.
        assert!(!terminal_owns_keyboard_for(true, false, false, false));
        assert!(!terminal_owns_keyboard_for(true, false, false, true));
        // Close-confirmation modal swallows everything, even unfocused.
        assert!(!terminal_owns_keyboard_for(false, true, false, false));
        assert!(!terminal_owns_keyboard_for(false, true, false, true));
        // Find bar waiting for focus, or any text field focused.
        assert!(!terminal_owns_keyboard_for(false, false, true, false));
        assert!(!terminal_owns_keyboard_for(false, false, false, true));
    }

    #[test]
    fn confirm_modal_handles_enter_escape_ignores_repeats_and_blocks_ime() {
        let mut config = Config::default();
        config.update.enabled = false;
        let mut app = App::new(
            None,
            Theme::default(),
            config,
            AppStartup {
                config_path_override: None,
                cli_theme: None,
                config_corrupt: false,
            },
            Arc::new(Mutex::new(LogBuffer::new(16))),
        );
        let (pty, _, input) = crate::pty::test_support::session();
        let mut tab = Tab::new(0, Terminal::new(20, 4, Theme::default()), pty);
        tab.running = true;
        app.tabs.push(tab);
        app.next_tab_id = 1;
        app.settings.open = true;

        // Open quit confirmation while Settings is open underneath.
        assert!(!app.request_quit(false));
        assert!(app.confirm_close.is_some());
        assert!(!app.terminal_owns_keyboard());

        // IME commits are blocked while modal is open.
        app.on_ime(&winit::event::Ime::Commit("hello".into()));
        assert!(input.try_recv().is_err());

        // Repeated Enter is ignored.
        assert_eq!(
            app.handle_confirm_key(&Key::Named(NamedKey::Enter), ElementState::Pressed, true),
            KeyOutcome::Continue
        );
        assert!(app.confirm_close.is_some());

        // Arbitrary keys (Space, characters) do neither confirm nor cancel.
        assert_eq!(
            app.handle_confirm_key(&Key::Named(NamedKey::Space), ElementState::Pressed, false),
            KeyOutcome::Continue
        );
        assert!(app.confirm_close.is_some());

        // Escape cancels ONLY the confirmation modal, keeping Settings open.
        assert_eq!(
            app.handle_confirm_key(&Key::Named(NamedKey::Escape), ElementState::Pressed, false),
            KeyOutcome::Continue
        );
        assert!(app.confirm_close.is_none());
        assert!(app.settings.open, "Settings underneath stays open");

        // Re-open and confirm with non-repeat Enter -> signals Exit with tabs intact.
        assert!(!app.request_quit(false));
        assert_eq!(
            app.handle_confirm_key(&Key::Named(NamedKey::Enter), ElementState::Pressed, false),
            KeyOutcome::Exit
        );
        assert!(app.confirm_close.is_none());
        assert_eq!(app.tabs.len(), 1, "Quit keeps tabs intact for session save");
    }
}
