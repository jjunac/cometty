use winit::event::KeyEvent;
use winit::keyboard::{Key, KeyLocation, ModifiersState, NamedKey, NativeKeyCode, PhysicalKey};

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

use super::shortcuts::*;

/// xterm modifier parameter: `1 + shift:1 + alt:2 + ctrl:4 + super:8`.
fn xterm_mod(modifiers: &ModifiersState) -> u8 {
    1 + u8::from(modifiers.shift_key())
        + 2 * u8::from(modifiers.alt_key())
        + 4 * u8::from(modifiers.control_key())
        + 8 * u8::from(modifiers.super_key())
}

/// CSI for `~`-style keys (`PgUp/PgDn/Ins/Del/F5-F12`).
fn tilde_seq(num: u8, mod_code: u8) -> Vec<u8> {
    if mod_code == 1 {
        format!("\x1b[{num}~").into_bytes()
    } else {
        format!("\x1b[{num};{mod_code}~").into_bytes()
    }
}

/// CSI for letter-suffix keys with `1;mod` (`arrows/Home/End/F1-F4` mods).
fn mod_letter(suffix: u8, mod_code: u8) -> Vec<u8> {
    vec![0x1b, b'[', b'1', b';', b'0' + mod_code, suffix]
}

/// SS3 letter (`ESC O <letter>`) unmodified, or CSI `1;<mod><letter>` when modified (`F1-F4`).
fn ss3_or_mod_letter(letter: u8, mod_code: u8) -> Vec<u8> {
    if mod_code == 1 {
        vec![0x1b, b'O', letter]
    } else {
        mod_letter(letter, mod_code)
    }
}

/// CSI letter (`ESC [ <letter>`) unmodified, or CSI `1;<mod><letter>` when modified (`Home/End`).
fn csi_or_mod_letter(letter: u8, mod_code: u8) -> Vec<u8> {
    if mod_code == 1 {
        vec![0x1b, b'[', letter]
    } else {
        mod_letter(letter, mod_code)
    }
}

/// Arrow key sequence: SS3 in cursor-app mode or CSI otherwise when unmodified,
/// or CSI `1;<mod><letter>` when modified.
fn arrow_seq(letter: u8, mod_code: u8, cursor_app: bool) -> Vec<u8> {
    if cursor_app {
        ss3_or_mod_letter(letter, mod_code)
    } else {
        csi_or_mod_letter(letter, mod_code)
    }
}

/// Prefix a byte slice with ESC (`0x1b`) for Alt-modified sequences.
fn esc_prefix(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 1);
    out.push(0x1b);
    out.extend_from_slice(bytes);
    out
}

/// DECKPAM application-keypad byte for a numpad char.
fn keypad_app_byte(ch: char) -> Option<&'static [u8]> {
    match ch {
        '0' => Some(b"\x1bOp"),
        '1' => Some(b"\x1bOq"),
        '2' => Some(b"\x1bOr"),
        '3' => Some(b"\x1bOs"),
        '4' => Some(b"\x1bOt"),
        '5' => Some(b"\x1bOu"),
        '6' => Some(b"\x1bOv"),
        '7' => Some(b"\x1bOw"),
        '8' => Some(b"\x1bOx"),
        '9' => Some(b"\x1bOy"),
        '-' => Some(b"\x1bOm"),
        ',' => Some(b"\x1bOl"),
        '.' => Some(b"\x1bOn"),
        '+' => Some(b"\x1bOk"),
        '*' => Some(b"\x1bOj"),
        '/' => Some(b"\x1bOo"),
        '=' => Some(b"\x1bOX"),
        _ => None,
    }
}

/// Base bytes for `Alt+character`: prefer the shifted logical char so
/// `Alt+Shift+A` stays `ESC A`; fall back to the modifierless key when the
/// logical key is an Option-composed char (macOS `Alt+a` -> `å`).
fn alt_base_bytes(logical_key: &Key, key_without_modifiers: &Key, shift: bool) -> Option<Vec<u8>> {
    let logic_s = match logical_key {
        Key::Character(s) => Some(s.as_str()),
        _ => None,
    };
    let plain_s = match key_without_modifiers {
        Key::Character(s) => Some(s.as_str()),
        _ => None,
    };
    match (logic_s, plain_s) {
        (Some(l), Some(p)) if l == p => Some(l.as_bytes().to_vec()),
        (Some(l), _) if l.is_ascii() && !l.is_empty() => Some(l.as_bytes().to_vec()),
        (_, Some(p)) if !p.is_empty() => {
            if shift && p.len() == 1 && p.as_bytes()[0].is_ascii_lowercase() {
                Some(vec![p.as_bytes()[0].to_ascii_uppercase()])
            } else {
                Some(p.as_bytes().to_vec())
            }
        }
        (Some(l), _) if !l.is_empty() => Some(l.as_bytes().to_vec()),
        _ => None,
    }
}

/// Bundled key-event inputs for [`map_key`] and its helpers.
struct KeyInput<'a> {
    logical_key: &'a Key,
    key_without_modifiers: &'a Key,
    text: Option<&'a str>,
    text_with_ctrl: Option<&'a str>,
    location: KeyLocation,
    pressed: bool,
    modifiers: &'a ModifiersState,
    cursor_app: bool,
    keypad_app: bool,
    input_config: &'a crate::config::InputConfig,
}

/// Returns `true` when the key belongs to an app-local or OS shortcut and must
/// not reach the PTY.
fn is_app_local_shortcut(input: &KeyInput<'_>) -> bool {
    let (key, modifiers, cfg) = (input.logical_key, input.modifiers, input.input_config);
    // Tab switching never reaches the PTY (cycle + direct jump).
    if is_tab_switch_shortcut(key, modifiers, cfg)
        || tab_direct_index(key, input.key_without_modifiers, modifiers, cfg).is_some()
    {
        return true;
    }
    // Close-tab, background park/peek, and font-zoom shortcuts are app-local too.
    // Plain `Ctrl+W` (word-erase / vim), `Ctrl+B` (tmux), and `Ctrl+_`
    // (readline undo) still pass through.
    if is_close_tab_shortcut(key, modifiers, cfg)
        || is_background_tab_shortcut(key, modifiers, cfg)
        || is_peek_background_shortcut(key, modifiers, cfg)
        || zoom_shortcut(
            key,
            PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
            modifiers,
            cfg,
        )
        .is_some()
    {
        return true;
    }
    // Super combos never reach the PTY (OS / app shortcuts),
    // except Cmd+Left/Right for beginning/end of line (all platforms).
    if modifiers.super_key() {
        let is_cmd_edit = matches!(
            key,
            Key::Named(NamedKey::ArrowLeft)
                | Key::Named(NamedKey::ArrowRight)
                | Key::Named(NamedKey::Backspace)
        ) && !modifiers.alt_key()
            && !modifiers.control_key();
        return !is_cmd_edit;
    }
    false
}

/// Encode `Ctrl` control-byte combinations (`Ctrl+letter`, `Ctrl+Space`, and
/// single-byte control characters already resolved by winit).
fn map_ctrl_key(input: &KeyInput<'_>) -> Option<Vec<u8>> {
    if !input.modifiers.control_key() || input.modifiers.alt_key() {
        return None;
    }
    if let Some(t) = input.text_with_ctrl
        && t.len() == 1
        && (t.as_bytes()[0] < 0x20 || t.as_bytes()[0] == 0x7f)
    {
        // Ctrl+letter already resolved to control byte by winit.
        // But avoid hijacking Ctrl+C etc. when user expects SIGINT? No,
        // terminal must send it.
        return Some(t.as_bytes().to_vec());
    }
    match input.logical_key {
        Key::Character(s) => {
            // logical_key ignores Ctrl, so this is the base char.
            if let Some(ch) = s.chars().next() {
                let lower = ch.to_ascii_lowercase() as u8;
                if lower.is_ascii_lowercase() {
                    return Some(vec![lower - b'a' + 1]);
                }
            }
        }
        Key::Named(NamedKey::Space) => return Some(vec![0x00]),
        _ => {}
    }
    None
}

/// Encode named keys (Enter, Backspace, Tab, Escape, Space, arrows, Home/End,
/// paging/editing, and F1–F12).
fn map_named_key(input: &KeyInput<'_>, alt_prefix: bool) -> Option<Vec<u8>> {
    let Key::Named(named) = input.logical_key else {
        return None;
    };
    let mods = input.modifiers;
    let shift = mods.shift_key();
    let alt = mods.alt_key();
    let ctrl = mods.control_key();
    let mod_code = xterm_mod(mods);

    let bytes = match named {
        NamedKey::Enter => {
            if input.location == KeyLocation::Numpad && input.keypad_app && !ctrl {
                let base = b"\x1bOM";
                if alt_prefix {
                    esc_prefix(base)
                } else {
                    base.to_vec()
                }
            } else if alt_prefix {
                vec![0x1b, b'\r']
            } else if shift && !ctrl && !mods.super_key() {
                // Shift+Enter sends LF while Enter sends CR (macOS/iTerm2
                // convention), so TUIs can tell newline from submit
                // without kitty keyboard protocol.
                b"\n".to_vec()
            } else {
                b"\r".to_vec()
            }
        }
        NamedKey::Backspace => {
            // Cmd+Backspace: delete to beginning of line (`Ctrl+U`).
            if mods.super_key() {
                vec![0x15]
            } else if alt_prefix {
                vec![0x1b, 0x7f]
            } else {
                vec![0x7f]
            }
        }
        NamedKey::Tab => {
            if shift && !alt {
                b"\x1b[Z".to_vec()
            } else if alt_prefix && shift {
                b"\x1b\x1b[Z".to_vec()
            } else if alt_prefix {
                vec![0x1b, b'\t']
            } else {
                b"\t".to_vec()
            }
        }
        NamedKey::Escape => {
            if alt_prefix {
                vec![0x1b, 0x1b]
            } else {
                vec![0x1b]
            }
        }
        NamedKey::Space => {
            if alt_prefix {
                vec![0x1b, b' ']
            } else {
                b" ".to_vec()
            }
        }
        NamedKey::ArrowUp => arrow_seq(b'A', mod_code, input.cursor_app),
        NamedKey::ArrowDown => arrow_seq(b'B', mod_code, input.cursor_app),
        NamedKey::ArrowRight => {
            // Cmd+Right: end of line (`Ctrl+E`, like other terminals;
            // `ESC[F` is often unbound in stock zsh).
            if mods.super_key() {
                vec![0x05]
            } else if mod_code == 3 {
                // Option+Right: forward word (`ESC f`).
                b"\x1bf".to_vec()
            } else {
                arrow_seq(b'C', mod_code, input.cursor_app)
            }
        }
        NamedKey::ArrowLeft => {
            // Cmd+Left: beginning of line (`Ctrl+A`, like other terminals;
            // `ESC[H` is often unbound in stock zsh).
            if mods.super_key() {
                vec![0x01]
            } else if mod_code == 3 {
                // Option+Left: backward word (`ESC b`).
                b"\x1bb".to_vec()
            } else {
                arrow_seq(b'D', mod_code, input.cursor_app)
            }
        }
        NamedKey::Home => csi_or_mod_letter(b'H', mod_code),
        NamedKey::End => csi_or_mod_letter(b'F', mod_code),
        NamedKey::PageUp => tilde_seq(5, mod_code),
        NamedKey::PageDown => tilde_seq(6, mod_code),
        NamedKey::Insert => tilde_seq(2, mod_code),
        NamedKey::Delete => tilde_seq(3, mod_code),
        NamedKey::F1 => ss3_or_mod_letter(b'P', mod_code),
        NamedKey::F2 => ss3_or_mod_letter(b'Q', mod_code),
        NamedKey::F3 => ss3_or_mod_letter(b'R', mod_code),
        NamedKey::F4 => ss3_or_mod_letter(b'S', mod_code),
        NamedKey::F5 => tilde_seq(15, mod_code),
        NamedKey::F6 => tilde_seq(17, mod_code),
        NamedKey::F7 => tilde_seq(18, mod_code),
        NamedKey::F8 => tilde_seq(19, mod_code),
        NamedKey::F9 => tilde_seq(20, mod_code),
        NamedKey::F10 => tilde_seq(21, mod_code),
        NamedKey::F11 => tilde_seq(23, mod_code),
        NamedKey::F12 => tilde_seq(24, mod_code),
        _ => return None,
    };
    Some(bytes)
}

/// DECKPAM: numpad digits/ops send SS3 instead of ASCII.
fn map_numpad_app_key(input: &KeyInput<'_>, alt_prefix: bool) -> Option<Vec<u8>> {
    if input.location != KeyLocation::Numpad || !input.keypad_app || input.modifiers.control_key() {
        return None;
    }
    let key_char = |key: &Key| match key {
        Key::Character(s) => s.chars().next(),
        _ => None,
    };
    let candidate = key_char(input.logical_key)
        .or_else(|| key_char(input.key_without_modifiers))
        .or_else(|| input.text.and_then(|t| t.chars().next()))?;
    let seq = keypad_app_byte(candidate)?;
    Some(if alt_prefix {
        esc_prefix(seq)
    } else {
        seq.to_vec()
    })
}

/// Testable core: map logical key + text to bytes.
fn map_key(input: &KeyInput<'_>) -> Option<Vec<u8>> {
    if !input.pressed || is_app_local_shortcut(input) {
        return None;
    }

    // AltGr (`Ctrl+Alt`) produces text below; it must not take the Alt prefix.
    let alt_prefix = input.modifiers.alt_key() && !input.modifiers.control_key();

    if let Some(bytes) = map_ctrl_key(input) {
        return Some(bytes);
    }
    if let Some(bytes) = map_named_key(input, alt_prefix) {
        return Some(bytes);
    }
    if let Some(bytes) = map_numpad_app_key(input, alt_prefix) {
        return Some(bytes);
    }

    // Alt+key sends ESC + base (AltGr excluded above via `!ctrl`).
    if alt_prefix {
        if let Key::Character(_) = input.logical_key
            && let Some(base) = alt_base_bytes(
                input.logical_key,
                input.key_without_modifiers,
                input.modifiers.shift_key(),
            )
        {
            return Some(esc_prefix(&base));
        }
        // Alt + non-character without a CSI encoding has no sequence.
        if let Key::Named(_) = input.logical_key {
            return None;
        }
    }

    if let Some(t) = input.text
        && !t.is_empty()
    {
        return Some(t.as_bytes().to_vec());
    }
    None
}

/// Test-only legacy helper for the bracketed sentinel byte layout. Production
/// paste goes through `app::clipboard::paste_bytes`, which normalizes and
/// wraps in one allocation.
#[allow(dead_code)]
#[cfg(test)]
pub fn wrap_bracketed_paste(text: &str, enabled: bool) -> Vec<u8> {
    if enabled {
        let mut out = Vec::with_capacity(text.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(text.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        text.as_bytes().to_vec()
    }
}

/// Map a winit KeyEvent to bytes to send to the PTY.
pub fn key_to_bytes(
    event: &KeyEvent,
    modifiers: &ModifiersState,
    cursor_app: bool,
    keypad_app: bool,
    input_config: &crate::config::InputConfig,
) -> Option<Vec<u8>> {
    if zoom_shortcut(
        &event.logical_key,
        event.physical_key,
        modifiers,
        input_config,
    )
    .is_some()
    {
        return None;
    }
    #[cfg(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "netbsd",
        target_os = "openbsd"
    ))]
    let text_with_ctrl = event.text_with_all_modifiers().map(|s| s as &str);
    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "netbsd",
        target_os = "openbsd"
    )))]
    let text_with_ctrl: Option<&str> = None;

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

    map_key(&KeyInput {
        logical_key: &event.logical_key,
        key_without_modifiers: &without,
        text: event.text.as_deref(),
        text_with_ctrl,
        location: event.location,
        pressed: event.state.is_pressed(),
        modifiers,
        cursor_app,
        keypad_app,
        input_config,
    })
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
