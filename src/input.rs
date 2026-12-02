use winit::event::{KeyEvent, MouseButton};
use winit::keyboard::{
    Key, KeyCode, KeyLocation, ModifiersState, NamedKey, NativeKeyCode, PhysicalKey,
};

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

/// Testable core: map logical key + text to bytes.
#[allow(clippy::too_many_arguments)]
fn map_key(
    logical_key: &Key,
    key_without_modifiers: &Key,
    text: Option<&str>,
    text_with_ctrl: Option<&str>,
    location: KeyLocation,
    pressed: bool,
    modifiers: &ModifiersState,
    cursor_app: bool,
    keypad_app: bool,
    input_config: &crate::config::InputConfig,
) -> Option<Vec<u8>> {
    if !pressed {
        return None;
    }

    // Tab switching never reaches the PTY (cycle + direct jump).
    if is_tab_switch_shortcut(logical_key, modifiers, input_config) {
        return None;
    }
    if tab_direct_index(logical_key, key_without_modifiers, modifiers, input_config).is_some() {
        return None;
    }
    // Close-tab, background park/peek, and font-zoom shortcuts are app-local too.
    // Plain `Ctrl+W` (word-erase / vim), `Ctrl+B` (tmux), and `Ctrl+_`
    // (readline undo) still pass through.
    if is_close_tab_shortcut(logical_key, modifiers, input_config)
        || is_background_tab_shortcut(logical_key, modifiers, input_config)
        || is_peek_background_shortcut(logical_key, modifiers, input_config)
        || zoom_shortcut(
            logical_key,
            PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
            modifiers,
            input_config,
        )
        .is_some()
    {
        return None;
    }
    // Super combos never reach the PTY (OS / app shortcuts),
    // except Cmd+Left/Right for beginning/end of line (all platforms).
    if modifiers.super_key() {
        let is_cmd_edit = matches!(
            logical_key,
            Key::Named(NamedKey::ArrowLeft)
                | Key::Named(NamedKey::ArrowRight)
                | Key::Named(NamedKey::Backspace)
        ) && !modifiers.alt_key()
            && !modifiers.control_key();
        if !is_cmd_edit {
            return None;
        }
    }

    let shift = modifiers.shift_key();
    let alt = modifiers.alt_key();
    let ctrl = modifiers.control_key();
    let mod_code = xterm_mod(modifiers);
    // AltGr (`Ctrl+Alt`) produces text below; it must not take the Alt prefix.
    let alt_prefix = alt && !ctrl;

    if ctrl && !alt {
        if let Some(t) = text_with_ctrl
            && !t.is_empty()
            && (t.as_bytes()[0] < 0x20 || t.as_bytes()[0] == 0x7f)
        {
            // Ctrl+letter already resolved to control byte by winit.
            // But avoid hijacking Ctrl+C etc. when user expects SIGINT? No,
            // terminal must send it.
            if t.len() == 1 {
                return Some(t.as_bytes().to_vec());
            }
        }
        if let Key::Character(s) = logical_key {
            // logical_key ignores Ctrl, so this is the base char.
            if let Some(ch) = s.chars().next() {
                let lower = ch.to_ascii_lowercase() as u8;
                if lower.is_ascii_lowercase() {
                    return Some(vec![lower - b'a' + 1]);
                }
            }
        } else if let Key::Named(NamedKey::Space) = logical_key {
            return Some(vec![0x00]);
        }
    }

    match logical_key {
        Key::Named(named) => match named {
            NamedKey::Enter => {
                if location == KeyLocation::Numpad && keypad_app && !ctrl {
                    let base = b"\x1bOM".to_vec();
                    if alt_prefix {
                        let mut out = vec![0x1b];
                        out.extend_from_slice(&base);
                        return Some(out);
                    }
                    return Some(base);
                }
                if alt_prefix {
                    return Some(vec![0x1b, b'\r']);
                }
                // Shift+Enter sends LF while Enter sends CR (macOS/iTerm2
                // convention), so TUIs can tell newline from submit
                // without kitty keyboard protocol.
                if shift && !ctrl && !modifiers.super_key() {
                    return Some(b"\n".to_vec());
                }
                return Some(b"\r".to_vec());
            }
            NamedKey::Backspace => {
                // Cmd+Backspace: delete to beginning of line (`Ctrl+U`).
                if modifiers.super_key() {
                    return Some(vec![0x15]);
                }
                if alt_prefix {
                    return Some(vec![0x1b, 0x7f]);
                }
                return Some(vec![0x7f]);
            }
            NamedKey::Tab => {
                if shift && !alt {
                    return Some(b"\x1b[Z".to_vec());
                }
                if alt_prefix {
                    if shift {
                        return Some(b"\x1b\x1b[Z".to_vec());
                    }
                    return Some(vec![0x1b, b'\t']);
                }
                return Some(b"\t".to_vec());
            }
            NamedKey::Escape => {
                if alt_prefix {
                    return Some(vec![0x1b, 0x1b]);
                }
                return Some(vec![0x1b]);
            }
            NamedKey::Space => {
                if alt_prefix {
                    return Some(vec![0x1b, b' ']);
                }
                return Some(b" ".to_vec());
            }
            NamedKey::ArrowUp => {
                if mod_code == 1 {
                    if cursor_app {
                        return Some(b"\x1bOA".to_vec());
                    }
                    return Some(b"\x1b[A".to_vec());
                }
                return Some(mod_letter(b'A', mod_code));
            }
            NamedKey::ArrowDown => {
                if mod_code == 1 {
                    if cursor_app {
                        return Some(b"\x1bOB".to_vec());
                    }
                    return Some(b"\x1b[B".to_vec());
                }
                return Some(mod_letter(b'B', mod_code));
            }
            NamedKey::ArrowRight => {
                // Cmd+Right: end of line (`Ctrl+E`, like other terminals;
                // `ESC[F` is often unbound in stock zsh).
                if modifiers.super_key() {
                    return Some(vec![0x05]);
                }
                // Option+Right: forward word (`ESC f`).
                if mod_code == 3 {
                    return Some(b"\x1bf".to_vec());
                }
                if mod_code == 1 {
                    if cursor_app {
                        return Some(b"\x1bOC".to_vec());
                    }
                    return Some(b"\x1b[C".to_vec());
                }
                return Some(mod_letter(b'C', mod_code));
            }
            NamedKey::ArrowLeft => {
                // Cmd+Left: beginning of line (`Ctrl+A`, like other terminals;
                // `ESC[H` is often unbound in stock zsh).
                if modifiers.super_key() {
                    return Some(vec![0x01]);
                }
                // Option+Left: backward word (`ESC b`).
                if mod_code == 3 {
                    return Some(b"\x1bb".to_vec());
                }
                if mod_code == 1 {
                    if cursor_app {
                        return Some(b"\x1bOD".to_vec());
                    }
                    return Some(b"\x1b[D".to_vec());
                }
                return Some(mod_letter(b'D', mod_code));
            }
            NamedKey::Home => {
                if mod_code == 1 {
                    return Some(b"\x1b[H".to_vec());
                }
                return Some(mod_letter(b'H', mod_code));
            }
            NamedKey::End => {
                if mod_code == 1 {
                    return Some(b"\x1b[F".to_vec());
                }
                return Some(mod_letter(b'F', mod_code));
            }
            NamedKey::PageUp => return Some(tilde_seq(5, mod_code)),
            NamedKey::PageDown => return Some(tilde_seq(6, mod_code)),
            NamedKey::Insert => return Some(tilde_seq(2, mod_code)),
            NamedKey::Delete => return Some(tilde_seq(3, mod_code)),
            NamedKey::F1 => {
                if mod_code == 1 {
                    return Some(b"\x1bOP".to_vec());
                }
                return Some(mod_letter(b'P', mod_code));
            }
            NamedKey::F2 => {
                if mod_code == 1 {
                    return Some(b"\x1bOQ".to_vec());
                }
                return Some(mod_letter(b'Q', mod_code));
            }
            NamedKey::F3 => {
                if mod_code == 1 {
                    return Some(b"\x1bOR".to_vec());
                }
                return Some(mod_letter(b'R', mod_code));
            }
            NamedKey::F4 => {
                if mod_code == 1 {
                    return Some(b"\x1bOS".to_vec());
                }
                return Some(mod_letter(b'S', mod_code));
            }
            NamedKey::F5 => return Some(tilde_seq(15, mod_code)),
            NamedKey::F6 => return Some(tilde_seq(17, mod_code)),
            NamedKey::F7 => return Some(tilde_seq(18, mod_code)),
            NamedKey::F8 => return Some(tilde_seq(19, mod_code)),
            NamedKey::F9 => return Some(tilde_seq(20, mod_code)),
            NamedKey::F10 => return Some(tilde_seq(21, mod_code)),
            NamedKey::F11 => return Some(tilde_seq(23, mod_code)),
            NamedKey::F12 => return Some(tilde_seq(24, mod_code)),
            _ => {}
        },
        Key::Character(_) => {}
        Key::Unidentified(_) | Key::Dead(_) => {}
    }

    // DECKPAM: numpad digits/ops send SS3 instead of ASCII.
    if location == KeyLocation::Numpad && keypad_app && !ctrl {
        let candidate = match logical_key {
            Key::Character(s) => s.chars().next(),
            _ => None,
        }
        .or_else(|| match key_without_modifiers {
            Key::Character(s) => s.chars().next(),
            _ => None,
        })
        .or_else(|| text.and_then(|t| t.chars().next()));
        if let Some(ch) = candidate
            && let Some(seq) = keypad_app_byte(ch)
        {
            if alt_prefix {
                let mut out = vec![0x1b];
                out.extend_from_slice(seq);
                return Some(out);
            }
            return Some(seq.to_vec());
        }
    }

    // Alt+key sends ESC + base (AltGr excluded above via `!ctrl`).
    if alt_prefix {
        if let Key::Character(_) = logical_key
            && let Some(base) = alt_base_bytes(logical_key, key_without_modifiers, shift)
        {
            let mut out = vec![0x1b];
            out.extend_from_slice(&base);
            return Some(out);
        }
        // Alt + non-character without a CSI encoding has no sequence.
        if let Key::Named(_) = logical_key {
            return None;
        }
    }

    if let Some(t) = text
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

/// Modifier bits for mouse reporting: shift=4, alt=8, ctrl=16.
/// Super is intentionally ignored (no xterm mouse bit).
pub fn mouse_modifier_bits(modifiers: &ModifiersState) -> u8 {
    4 * u8::from(modifiers.shift_key())
        + 8 * u8::from(modifiers.alt_key())
        + 16 * u8::from(modifiers.control_key())
}

/// Base button code for press/drag (`0=left, 1=middle, 2=right`).
/// Back/Forward/Other have no xterm code and return `None` (drop).
pub fn mouse_button_base(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        _ => None,
    }
}

/// Core mouse encoder. `cb_base` is the pre-modifier code
/// (`0/1/2` press and SGR release, `3` legacy release, `32-35` motion,
/// `64/65` wheel).
/// `col`/`row` are 0-based view cells; encoded 1-based.
/// SGR (`1006`) uses `ESC[<cb;x;yM/m`; otherwise legacy X10
/// `ESC[M Cb Cx Cy`. Legacy returns `None` when out of range.
pub fn encode_mouse(
    cb_base: u8,
    col: usize,
    row: usize,
    modifiers: &ModifiersState,
    sgr: bool,
    is_release: bool,
) -> Option<Vec<u8>> {
    let cb = cb_base.saturating_add(mouse_modifier_bits(modifiers));
    let x = col.saturating_add(1);
    let y = row.saturating_add(1);
    if sgr {
        let suffix = if is_release { b'm' } else { b'M' };
        let mut out = Vec::with_capacity(16);
        out.extend_from_slice(b"\x1b[<");
        out.extend_from_slice(cb.to_string().as_bytes());
        out.push(b';');
        out.extend_from_slice(x.to_string().as_bytes());
        out.push(b';');
        out.extend_from_slice(y.to_string().as_bytes());
        out.push(suffix);
        Some(out)
    } else {
        if x > 223 || y > 223 || cb > 223 {
            return None;
        }
        // `cb + 32` always fits: `cb <= 65+28=93` in practice.
        Some(vec![
            0x1b,
            b'[',
            b'M',
            cb.saturating_add(32),
            (x as u8).saturating_add(32),
            (y as u8).saturating_add(32),
        ])
    }
}

/// Press event for `1000/1002/1003`.
pub fn encode_mouse_press(
    button: MouseButton,
    col: usize,
    row: usize,
    modifiers: &ModifiersState,
    sgr: bool,
) -> Option<Vec<u8>> {
    let base = mouse_button_base(button)?;
    encode_mouse(base, col, row, modifiers, sgr, false)
}

/// Release event for `1000/1002/1003`.
/// SGR (`1006`) encodes the released button (`0/1/2`) with suffix `m`;
/// legacy X10 has no per-button release code and uses `Cb=3`.
pub fn encode_mouse_release(
    button: MouseButton,
    col: usize,
    row: usize,
    modifiers: &ModifiersState,
    sgr: bool,
) -> Option<Vec<u8>> {
    let base = mouse_button_base(button)?;
    encode_mouse(if sgr { base } else { 3 }, col, row, modifiers, sgr, true)
}

/// Drag motion while a button is held: `Cb = button + 32`.
/// `held_base` is `0/1/2` for left/middle/right.
pub fn encode_mouse_drag(
    held_base: u8,
    col: usize,
    row: usize,
    modifiers: &ModifiersState,
    sgr: bool,
) -> Option<Vec<u8>> {
    encode_mouse(
        held_base.saturating_add(32),
        col,
        row,
        modifiers,
        sgr,
        false,
    )
}

/// Hover motion with no button held (`Cb=35`, SGR suffix `M`).
pub fn encode_mouse_hover(
    col: usize,
    row: usize,
    modifiers: &ModifiersState,
    sgr: bool,
) -> Option<Vec<u8>> {
    encode_mouse(35, col, row, modifiers, sgr, false)
}

/// Wheel event: `up=true` is `64`, else `65`. Always suffix `M`.
pub fn encode_mouse_wheel(
    up: bool,
    col: usize,
    row: usize,
    modifiers: &ModifiersState,
    sgr: bool,
) -> Option<Vec<u8>> {
    encode_mouse(if up { 64 } else { 65 }, col, row, modifiers, sgr, false)
}

/// Explicit-copy shortcut, gated by [`crate::config::InputConfig`].
pub fn is_copy_shortcut(
    logical_key: &Key,
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> bool {
    let Key::Character(s) = logical_key else {
        return false;
    };
    if s.to_ascii_lowercase() != config.copy_key.to_ascii_lowercase() {
        return false;
    }
    if config.copy_super
        && modifiers.super_key()
        && !modifiers.shift_key()
        && !modifiers.control_key()
        && !modifiers.alt_key()
    {
        return true;
    }
    config.copy_ctrl_shift
        && modifiers.control_key()
        && modifiers.shift_key()
        && !modifiers.super_key()
        && !modifiers.alt_key()
}

/// Explicit-paste shortcut, gated by [`crate::config::InputConfig`].
pub fn is_paste_shortcut(
    logical_key: &Key,
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> bool {
    let Key::Character(s) = logical_key else {
        return false;
    };
    if s.to_ascii_lowercase() != config.paste_key.to_ascii_lowercase() {
        return false;
    }
    if config.paste_super
        && modifiers.super_key()
        && !modifiers.control_key()
        && !modifiers.alt_key()
    {
        return true;
    }
    config.paste_ctrl_shift
        && modifiers.control_key()
        && modifiers.shift_key()
        && !modifiers.super_key()
        && !modifiers.alt_key()
}

/// New-tab shortcut, gated by [`crate::config::InputConfig`].
/// Shift is excluded so `Ctrl+Shift+T` stays free for a future
/// reopen-closed-tab binding. Consumed locally, never reaches the PTY.
pub fn is_new_tab_shortcut(
    logical_key: &Key,
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> bool {
    let Key::Character(s) = logical_key else {
        return false;
    };
    if s.to_ascii_lowercase() != config.new_tab_key.to_ascii_lowercase() {
        return false;
    }
    if modifiers.shift_key() || modifiers.alt_key() {
        return false;
    }
    let ctrl = config.new_tab_ctrl && modifiers.control_key() && !modifiers.super_key();
    let sup = config.new_tab_super && modifiers.super_key() && !modifiers.control_key();
    ctrl != sup
}

/// Close-tab shortcut, gated by [`crate::config::InputConfig`].
/// `Cmd+W` on macOS, `Ctrl+Shift+W` elsewhere; plain `Ctrl+W` stays free
/// for shell word-erase / vim because `Shift` is required on `Ctrl`, and
/// `Cmd+Shift+W` stays free for a future close-window binding. Consumed
/// locally, never reaches the PTY.
pub fn is_close_tab_shortcut(
    logical_key: &Key,
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> bool {
    let Key::Character(s) = logical_key else {
        return false;
    };
    if !s.eq_ignore_ascii_case(&config.close_tab_key) {
        return false;
    }
    if modifiers.alt_key() {
        return false;
    }
    let sup = config.close_tab_super
        && modifiers.super_key()
        && !modifiers.control_key()
        && !modifiers.shift_key();
    let ctrl = config.close_tab_ctrl_shift
        && modifiers.control_key()
        && modifiers.shift_key()
        && !modifiers.super_key();
    sup != ctrl
}

/// Park/unpark shortcut, gated by [`crate::config::InputConfig`].
/// `Cmd+B` on macOS, `Ctrl+Shift+B` elsewhere; plain `Ctrl+B` stays free
/// for tmux/vim because `Shift` is required. Consumed locally, never
/// reaches the PTY.
pub fn is_background_tab_shortcut(
    logical_key: &Key,
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> bool {
    let Key::Character(s) = logical_key else {
        return false;
    };
    if s.to_ascii_lowercase() != config.background_key.to_ascii_lowercase() {
        return false;
    }
    if modifiers.alt_key() {
        return false;
    }
    let sup = config.background_super
        && modifiers.super_key()
        && !modifiers.control_key()
        && !modifiers.shift_key();
    let ctrl = config.background_ctrl_shift
        && modifiers.control_key()
        && modifiers.shift_key()
        && !modifiers.super_key();
    sup != ctrl
}

/// Peek toggle shortcut: `Cmd+Shift+B` (and the opt-in
/// `Ctrl+Shift+Alt+B` fallback, off by default because Ctrl+Alt is AltGr
/// on many layouts). Consumed locally, never reaches the PTY.
pub fn is_peek_background_shortcut(
    logical_key: &Key,
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> bool {
    let Key::Character(s) = logical_key else {
        return false;
    };
    if s.to_ascii_lowercase() != config.background_key.to_ascii_lowercase() {
        return false;
    }
    if modifiers.control_key() && modifiers.alt_key() {
        return config.peek_ctrl_shift_alt && modifiers.shift_key() && !modifiers.super_key();
    }
    config.peek_super_shift
        && modifiers.super_key()
        && modifiers.shift_key()
        && !modifiers.control_key()
        && !modifiers.alt_key()
}

/// Tab-cycle shortcut, gated by [`crate::config::InputConfig`].
/// `Ctrl+Tab` cycles forward, `Ctrl+Shift+Tab` cycles back (same for
/// `Super` when enabled). Consumed locally so the PTY never sees them.
pub fn is_tab_switch_shortcut(
    logical_key: &Key,
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> bool {
    if *logical_key != Key::Named(NamedKey::Tab) {
        return false;
    }
    if modifiers.alt_key() {
        return false;
    }
    let ctrl = config.tab_switch_ctrl && modifiers.control_key() && !modifiers.super_key();
    let sup = config.tab_switch_super && modifiers.super_key() && !modifiers.control_key();
    ctrl != sup
}

/// Cycle direction for [`is_tab_switch_shortcut`]: back when `Shift` is
/// held (`Ctrl+Shift+Tab`), forward otherwise.
pub fn tab_switch_delta(modifiers: &ModifiersState) -> isize {
    if modifiers.shift_key() { -1 } else { 1 }
}

/// Direct `Super+1..9` tab jump (0-based index), gated by
/// `tab_switch_super`. `Shift` is ignored so layouts where digits need
/// `Shift` still work; `Ctrl`/`Alt` reject. The base key comes from
/// `key_without_modifiers` first (layout-independent), falling back to
/// the logical key. Consumed locally, never reaches the PTY.
pub fn tab_direct_index(
    logical_key: &Key,
    key_without_modifiers: &Key,
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> Option<usize> {
    if !config.tab_switch_super {
        return None;
    }
    if !modifiers.super_key() || modifiers.control_key() || modifiers.alt_key() {
        return None;
    }
    fn digit_index(key: &Key) -> Option<usize> {
        if let Key::Character(s) = key
            && let Some(ch) = s.chars().next()
            && ('1'..='9').contains(&ch)
        {
            return Some((ch as u8 - b'1') as usize);
        }
        None
    }
    digit_index(key_without_modifiers).or_else(|| digit_index(logical_key))
}

/// A split-pane command resolved from a key press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneShortcut {
    /// New pane to the right of the focused one.
    SplitRight,
    /// New pane below the focused one.
    SplitDown,
    Focus(crate::panes::Direction),
    Resize(crate::panes::Direction),
    ToggleZoom,
    Equalize,
}

impl PaneShortcut {
    /// Splits work on a single pane; every other command only means
    /// something in a split tab and otherwise leaves the key to the shell.
    pub fn needs_split(self) -> bool {
        matches!(self, Self::SplitRight | Self::SplitDown)
    }

    /// Commands that must not repeat while the key is held.
    pub fn ignores_repeat(self) -> bool {
        !matches!(self, Self::Focus(_) | Self::Resize(_))
    }
}

/// Pane shortcuts, gated by [`crate::config::InputConfig`] (`panes_super`,
/// `panes_ctrl_shift`, `split_key`). Consumed locally, never reach the PTY.
///
/// - `Cmd`: `D` split right, `Shift+D` split down, `Alt+Arrow` focus,
///   `Ctrl+Arrow` resize, `Shift+Enter` zoom, `Shift+E` equalize.
/// - `Ctrl+Shift`: `Ctrl+Shift+D` split right, `Ctrl+Shift+Alt+D` split down,
///   `Alt+Shift+Arrow` focus, `Ctrl+Alt+Shift+Arrow` resize,
///   `Ctrl+Shift+Enter` zoom, `Ctrl+Shift+E` equalize.
///
/// Alt is never combined with a letter on the `Cmd` set: macOS composes
/// `Alt+letter` into other characters.
pub fn pane_shortcut(
    logical_key: &Key,
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> Option<PaneShortcut> {
    use crate::panes::Direction;
    let (ctrl, alt, shift, sup) = (
        modifiers.control_key(),
        modifiers.alt_key(),
        modifiers.shift_key(),
        modifiers.super_key(),
    );
    let arrow = match logical_key {
        Key::Named(NamedKey::ArrowLeft) => Some(Direction::Left),
        Key::Named(NamedKey::ArrowRight) => Some(Direction::Right),
        Key::Named(NamedKey::ArrowUp) => Some(Direction::Up),
        Key::Named(NamedKey::ArrowDown) => Some(Direction::Down),
        _ => None,
    };
    let letter =
        |wanted: &str| matches!(logical_key, Key::Character(s) if s.eq_ignore_ascii_case(wanted));
    if config.panes_super && sup {
        if let Some(dir) = arrow {
            if alt && !ctrl && !shift {
                return Some(PaneShortcut::Focus(dir));
            }
            if ctrl && !alt && !shift {
                return Some(PaneShortcut::Resize(dir));
            }
            return None;
        }
        if ctrl || alt {
            return None;
        }
        if letter(&config.split_key) {
            return Some(if shift {
                PaneShortcut::SplitDown
            } else {
                PaneShortcut::SplitRight
            });
        }
        if shift && *logical_key == Key::Named(NamedKey::Enter) {
            return Some(PaneShortcut::ToggleZoom);
        }
        if shift && letter("e") {
            return Some(PaneShortcut::Equalize);
        }
        return None;
    }
    if config.panes_ctrl_shift && !sup && shift {
        if let Some(dir) = arrow {
            if ctrl && alt {
                return Some(PaneShortcut::Resize(dir));
            }
            if alt && !ctrl {
                return Some(PaneShortcut::Focus(dir));
            }
            return None;
        }
        if !ctrl {
            return None;
        }
        if letter(&config.split_key) {
            return Some(if alt {
                PaneShortcut::SplitDown
            } else {
                PaneShortcut::SplitRight
            });
        }
        if alt {
            return None;
        }
        if *logical_key == Key::Named(NamedKey::Enter) {
            return Some(PaneShortcut::ToggleZoom);
        }
        if letter("e") {
            return Some(PaneShortcut::Equalize);
        }
    }
    None
}

/// Prompt-to-prompt navigation direction (`OSC 133`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptJump {
    Prev,
    Next,
}

/// Prompt jump shortcut (`Cmd/Super+Up/Down` and optionally
/// `Ctrl+Shift+Up/Down`), gated by [`crate::config::InputConfig`].
pub fn prompt_jump_shortcut(
    logical_key: &Key,
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> Option<PromptJump> {
    let dir = match logical_key {
        Key::Named(NamedKey::ArrowUp) => PromptJump::Prev,
        Key::Named(NamedKey::ArrowDown) => PromptJump::Next,
        _ => return None,
    };
    if modifiers.alt_key() {
        return None;
    }
    let sup = config.prompt_jump_super
        && modifiers.super_key()
        && !modifiers.control_key()
        && !modifiers.shift_key();
    let ctrl_shift = config.prompt_jump_ctrl_shift
        && modifiers.control_key()
        && modifiers.shift_key()
        && !modifiers.super_key();
    (sup != ctrl_shift).then_some(dir)
}

/// Font zoom shortcut action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomAction {
    In,
    Out,
    Reset,
}

/// Font zoom shortcut (`Cmd`/`Ctrl` + `+`/`=`/`-`/`0` and numpad equivalents),
/// gated by [`crate::config::InputConfig`].
///
/// Layout handling:
/// - Zoom in matches logical `+` or `=` (with or without `Shift`, covering US
///   QWERTY, French AZERTY, and German QWERTZ) plus `NumpadAdd`.
/// - Zoom out matches logical `-` or `NumpadSubtract` without `Shift`, leaving
///   `Ctrl+Shift+-` (`Ctrl+_`, readline/emacs undo) free for the PTY.
/// - Zoom reset matches logical `0`, plus unshifted physical `Digit0`/`Numpad0`
///   so layouts where `0` is shifted (such as French AZERTY `à`/`0`) reset on
///   both `Cmd+à` and `Cmd+Shift+à`.
pub fn zoom_shortcut(
    logical_key: &Key,
    physical_key: PhysicalKey,
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> Option<ZoomAction> {
    if modifiers.alt_key() {
        return None;
    }
    let sup = config.zoom_super && modifiers.super_key() && !modifiers.control_key();
    let ctrl = config.zoom_ctrl && modifiers.control_key() && !modifiers.super_key();
    if ctrl == sup {
        return None;
    }
    let ch = match logical_key {
        Key::Character(s) => Some(s.as_str()),
        _ => None,
    };
    if matches!(ch, Some("+" | "=")) || physical_key == PhysicalKey::Code(KeyCode::NumpadAdd) {
        return Some(ZoomAction::In);
    }
    if !modifiers.shift_key()
        && (ch == Some("-") || physical_key == PhysicalKey::Code(KeyCode::NumpadSubtract))
    {
        return Some(ZoomAction::Out);
    }
    if ch == Some("0")
        || (!modifiers.shift_key()
            && matches!(
                physical_key,
                PhysicalKey::Code(KeyCode::Digit0 | KeyCode::Numpad0)
            ))
    {
        return Some(ZoomAction::Reset);
    }
    None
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

    map_key(
        &event.logical_key,
        &without,
        event.text.as_deref(),
        text_with_ctrl,
        event.location,
        event.state.is_pressed(),
        modifiers,
        cursor_app,
        keypad_app,
        input_config,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::InputConfig;
    use winit::event::ElementState;
    use winit::keyboard::ModifiersState;

    fn cfg() -> InputConfig {
        InputConfig::default()
    }

    fn plain(logical: &Key, text: Option<&str>, modifiers: &ModifiersState) -> Option<Vec<u8>> {
        map_key(
            logical,
            logical,
            text,
            text,
            KeyLocation::Standard,
            true,
            modifiers,
            false,
            false,
            &cfg(),
        )
    }

    #[test]
    fn enter_maps_to_cr() {
        let out = plain(
            &Key::Named(NamedKey::Enter),
            Some("\r"),
            &ModifiersState::empty(),
        );
        assert_eq!(out, Some(b"\r".to_vec()));
    }

    #[test]
    fn shift_enter_sends_lf() {
        // Shift+Enter is LF so TUIs can tell it apart from Enter (CR).
        assert_eq!(
            plain(
                &Key::Named(NamedKey::Enter),
                Some("\r"),
                &ModifiersState::SHIFT
            ),
            Some(b"\n".to_vec())
        );
        // Modified variants keep the old CR mapping.
        assert_eq!(
            plain(
                &Key::Named(NamedKey::Enter),
                Some("\r"),
                &(ModifiersState::SHIFT | ModifiersState::CONTROL)
            ),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            plain(
                &Key::Named(NamedKey::Enter),
                Some("\r"),
                &(ModifiersState::SHIFT | ModifiersState::SUPER)
            ),
            // Super combos never reach the PTY (OS / app shortcuts).
            None
        );
        // Alt+Enter stays ESC + CR (Alt prefix takes precedence).
        assert_eq!(
            plain(
                &Key::Named(NamedKey::Enter),
                Some("\r"),
                &(ModifiersState::SHIFT | ModifiersState::ALT)
            ),
            Some(vec![0x1b, b'\r'])
        );
    }

    #[test]
    fn arrows_map() {
        let out = plain(
            &Key::Named(NamedKey::ArrowUp),
            None,
            &ModifiersState::empty(),
        );
        assert_eq!(out, Some(b"\x1b[A".to_vec()));
    }

    #[test]
    fn text_passthrough() {
        let out = plain(
            &Key::Character("a".into()),
            Some("a"),
            &ModifiersState::empty(),
        );
        assert_eq!(out, Some(b"a".to_vec()));
    }

    #[test]
    fn release_ignored() {
        let out = map_key(
            &Key::Character("a".into()),
            &Key::Character("a".into()),
            Some("a"),
            Some("a"),
            KeyLocation::Standard,
            false,
            &ModifiersState::empty(),
            false,
            false,
            &cfg(),
        );
        assert_eq!(out, None);
    }

    #[test]
    fn key_event_wrapper_text() {
        // Exercise the real KeyEvent path via a synthetic event built by winit?
        // winit doesn't allow struct-literal construction (private fields), so
        // we only test map_key here; integration is covered by manual run.
        let _ = ElementState::Pressed;
    }

    #[test]
    fn bracketed_wrap_adds_sentinels_when_enabled() {
        assert_eq!(wrap_bracketed_paste("hi", false), b"hi".to_vec());
        assert_eq!(
            wrap_bracketed_paste("hi", true),
            b"\x1b[200~hi\x1b[201~".to_vec()
        );
    }

    #[test]
    fn copy_paste_shortcuts() {
        use winit::keyboard::ModifiersState;
        let cfg = cfg();
        let c: Key = Key::Character("c".into());
        let v: Key = Key::Character("v".into());
        let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
        assert!(is_copy_shortcut(&c, &ctrl_shift, &cfg));
        assert!(!is_copy_shortcut(&v, &ctrl_shift, &cfg));
        assert!(is_paste_shortcut(&v, &ctrl_shift, &cfg));
        assert!(!is_paste_shortcut(&c, &ctrl_shift, &cfg));
        assert!(!is_copy_shortcut(&c, &ModifiersState::CONTROL, &cfg));
        let cmd = ModifiersState::SUPER;
        assert!(is_copy_shortcut(&c, &cmd, &cfg));
        assert!(is_paste_shortcut(&v, &cmd, &cfg));
    }

    #[test]
    fn new_tab_shortcut() {
        use winit::keyboard::ModifiersState;
        let cfg = cfg();
        let t: Key = Key::Character("t".into());
        let t_upper: Key = Key::Character("T".into());
        let c: Key = Key::Character("c".into());
        assert!(is_new_tab_shortcut(&t, &ModifiersState::CONTROL, &cfg));
        assert!(is_new_tab_shortcut(&t, &ModifiersState::SUPER, &cfg));
        assert!(is_new_tab_shortcut(
            &t_upper,
            &ModifiersState::CONTROL,
            &cfg
        ));
        assert!(!is_new_tab_shortcut(&c, &ModifiersState::CONTROL, &cfg));
        assert!(!is_new_tab_shortcut(&t, &ModifiersState::empty(), &cfg));
        // Shift / Alt variants stay free for future bindings.
        assert!(!is_new_tab_shortcut(
            &t,
            &(ModifiersState::CONTROL | ModifiersState::SHIFT),
            &cfg
        ));
        assert!(!is_new_tab_shortcut(
            &t,
            &(ModifiersState::CONTROL | ModifiersState::ALT),
            &cfg
        ));
        // Both modifiers at once is not a tab shortcut.
        assert!(!is_new_tab_shortcut(
            &t,
            &(ModifiersState::CONTROL | ModifiersState::SUPER),
            &cfg
        ));
    }

    #[test]
    fn close_tab_shortcut_is_app_local_and_plain_ctrl_w_still_reaches_the_pty() {
        let cfg = cfg();
        let w: Key = Key::Character("w".into());
        let w_upper: Key = Key::Character("W".into());
        let c: Key = Key::Character("c".into());
        let ctrl = ModifiersState::CONTROL;
        let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
        let sup = ModifiersState::SUPER;
        let sup_shift = ModifiersState::SUPER | ModifiersState::SHIFT;

        // Cmd+W and Ctrl+Shift+W match regardless of case.
        assert!(is_close_tab_shortcut(&w, &sup, &cfg));
        assert!(is_close_tab_shortcut(&w_upper, &sup, &cfg));
        assert!(is_close_tab_shortcut(&w, &ctrl_shift, &cfg));
        assert!(is_close_tab_shortcut(&w_upper, &ctrl_shift, &cfg));

        // Plain Ctrl+W belongs to the shell/vim; Cmd+Shift+W and other combos stay free.
        assert!(!is_close_tab_shortcut(&w, &ctrl, &cfg));
        assert!(!is_close_tab_shortcut(&w, &sup_shift, &cfg));
        assert!(!is_close_tab_shortcut(&w, &ModifiersState::empty(), &cfg));
        assert!(!is_close_tab_shortcut(&w, &ModifiersState::SHIFT, &cfg));
        assert!(!is_close_tab_shortcut(
            &w,
            &(sup | ModifiersState::ALT),
            &cfg
        ));
        assert!(!is_close_tab_shortcut(
            &w,
            &(ctrl_shift | ModifiersState::ALT),
            &cfg
        ));
        assert!(!is_close_tab_shortcut(&w, &(ctrl | sup), &cfg));
        assert!(!is_close_tab_shortcut(&w, &(ctrl_shift | sup), &cfg));
        assert!(!is_close_tab_shortcut(&c, &sup, &cfg));
        assert!(!is_close_tab_shortcut(
            &Key::Named(NamedKey::Escape),
            &sup,
            &cfg
        ));

        // Consumed locally: no bytes reach the PTY.
        assert_eq!(plain(&w, Some("w"), &sup), None);
        assert_eq!(plain(&w_upper, Some("W"), &ctrl_shift), None);
        // Plain Ctrl+W still encodes `0x17` (WERASE) for the PTY.
        assert_eq!(plain(&w, Some("w"), &ctrl), Some(vec![0x17]));

        // Config toggles and custom key are respected.
        let mut off_super = cfg.clone();
        off_super.close_tab_super = false;
        assert!(!is_close_tab_shortcut(&w, &sup, &off_super));
        assert!(is_close_tab_shortcut(&w, &ctrl_shift, &off_super));

        let mut off_ctrl = cfg.clone();
        off_ctrl.close_tab_ctrl_shift = false;
        assert!(is_close_tab_shortcut(&w, &sup, &off_ctrl));
        assert!(!is_close_tab_shortcut(&w, &ctrl_shift, &off_ctrl));

        let mut custom = cfg.clone();
        custom.close_tab_key = "q".to_string();
        let q: Key = Key::Character("q".into());
        assert!(is_close_tab_shortcut(&q, &sup, &custom));
        assert!(!is_close_tab_shortcut(&w, &sup, &custom));
    }

    #[test]
    fn f_keys_plain() {
        assert_eq!(
            plain(&Key::Named(NamedKey::F1), None, &ModifiersState::empty()),
            Some(b"\x1bOP".to_vec())
        );
        assert_eq!(
            plain(&Key::Named(NamedKey::F5), None, &ModifiersState::empty()),
            Some(b"\x1b[15~".to_vec())
        );
        assert_eq!(
            plain(&Key::Named(NamedKey::F12), None, &ModifiersState::empty()),
            Some(b"\x1b[24~".to_vec())
        );
    }

    #[test]
    fn modified_arrows_and_home() {
        let shift = ModifiersState::SHIFT;
        let ctrl = ModifiersState::CONTROL;
        let alt = ModifiersState::ALT;
        assert_eq!(
            plain(&Key::Named(NamedKey::ArrowUp), None, &shift),
            Some(b"\x1b[1;2A".to_vec())
        );
        assert_eq!(
            plain(&Key::Named(NamedKey::ArrowLeft), None, &ctrl),
            Some(b"\x1b[1;5D".to_vec())
        );
        assert_eq!(
            plain(&Key::Named(NamedKey::ArrowUp), None, &alt),
            Some(b"\x1b[1;3A".to_vec())
        );
        assert_eq!(
            plain(&Key::Named(NamedKey::Home), None, &shift),
            Some(b"\x1b[1;2H".to_vec())
        );
        assert_eq!(
            plain(&Key::Named(NamedKey::PageUp), None, &shift),
            Some(b"\x1b[5;2~".to_vec())
        );
        assert_eq!(
            plain(&Key::Named(NamedKey::F1), None, &ctrl),
            Some(b"\x1b[1;5P".to_vec())
        );
        assert_eq!(
            plain(&Key::Named(NamedKey::F5), None, &shift),
            Some(b"\x1b[15;2~".to_vec())
        );
    }

    #[test]
    fn shift_tab_is_backtab() {
        assert_eq!(
            plain(
                &Key::Named(NamedKey::Tab),
                Some("\t"),
                &ModifiersState::SHIFT
            ),
            Some(b"\x1b[Z".to_vec())
        );
    }

    #[test]
    fn tab_switch_is_reserved() {
        let cfg = cfg();
        let tab: Key = Key::Named(NamedKey::Tab);
        assert!(is_tab_switch_shortcut(&tab, &ModifiersState::CONTROL, &cfg));
        assert!(is_tab_switch_shortcut(
            &tab,
            &(ModifiersState::CONTROL | ModifiersState::SHIFT),
            &cfg
        ));
        assert!(!is_tab_switch_shortcut(
            &tab,
            &ModifiersState::empty(),
            &cfg
        ));
        assert!(!is_tab_switch_shortcut(&tab, &ModifiersState::SHIFT, &cfg));
        assert_eq!(plain(&tab, Some("\t"), &ModifiersState::CONTROL), None);
    }

    #[test]
    fn tab_switch_delta_follows_shift() {
        assert_eq!(tab_switch_delta(&ModifiersState::CONTROL), 1);
        assert_eq!(
            tab_switch_delta(&(ModifiersState::CONTROL | ModifiersState::SHIFT)),
            -1
        );
        assert_eq!(tab_switch_delta(&ModifiersState::SUPER), 1);
        assert_eq!(
            tab_switch_delta(&(ModifiersState::SUPER | ModifiersState::SHIFT)),
            -1
        );
    }

    #[test]
    fn tab_direct_index_jumps_on_super_digit() {
        let cfg = cfg();
        let one: Key = Key::Character("1".into());
        let nine: Key = Key::Character("9".into());
        let zero: Key = Key::Character("0".into());
        let a: Key = Key::Character("a".into());
        assert_eq!(
            tab_direct_index(&one, &one, &ModifiersState::SUPER, &cfg),
            Some(0)
        );
        assert_eq!(
            tab_direct_index(&nine, &nine, &ModifiersState::SUPER, &cfg),
            Some(8)
        );
        assert_eq!(
            tab_direct_index(&zero, &zero, &ModifiersState::SUPER, &cfg),
            None
        );
        assert_eq!(tab_direct_index(&a, &a, &ModifiersState::SUPER, &cfg), None);
        // No Super, Ctrl, or Alt combos never jump.
        assert_eq!(
            tab_direct_index(&one, &one, &ModifiersState::empty(), &cfg),
            None
        );
        assert_eq!(
            tab_direct_index(
                &one,
                &one,
                &(ModifiersState::SUPER | ModifiersState::CONTROL),
                &cfg
            ),
            None
        );
        assert_eq!(
            tab_direct_index(
                &one,
                &one,
                &(ModifiersState::SUPER | ModifiersState::ALT),
                &cfg
            ),
            None
        );
        // Shift is ignored so shifted layouts still jump; the
        // modifierless base recovers `!` -> `1`.
        let bang: Key = Key::Character("!".into());
        assert_eq!(
            tab_direct_index(
                &bang,
                &one,
                &(ModifiersState::SUPER | ModifiersState::SHIFT),
                &cfg
            ),
            Some(0)
        );
        // Disabled in config.
        let mut off = cfg.clone();
        off.tab_switch_super = false;
        assert_eq!(
            tab_direct_index(&one, &one, &ModifiersState::SUPER, &off),
            None
        );
        // Direct jumps never reach the PTY.
        let out = map_key(
            &one,
            &one,
            Some("1"),
            Some("1"),
            KeyLocation::Standard,
            true,
            &ModifiersState::SUPER,
            false,
            false,
            &cfg,
        );
        assert_eq!(out, None);
    }

    #[test]
    fn alt_prefixes_printable() {
        let a: Key = Key::Character("a".into());
        assert_eq!(
            plain(&a, None, &ModifiersState::ALT),
            Some(vec![0x1b, b'a'])
        );
        let upper: Key = Key::Character("A".into());
        assert_eq!(
            plain(&upper, None, &ModifiersState::ALT),
            Some(vec![0x1b, b'A'])
        );
        // Option+Left/Right move by word (`ESC b/f`).
        assert_eq!(
            plain(&Key::Named(NamedKey::ArrowLeft), None, &ModifiersState::ALT),
            Some(b"\x1bb".to_vec())
        );
        assert_eq!(
            plain(
                &Key::Named(NamedKey::ArrowRight),
                None,
                &ModifiersState::ALT
            ),
            Some(b"\x1bf".to_vec())
        );
        // Alt+Enter is ESC + CR.
        assert_eq!(
            plain(
                &Key::Named(NamedKey::Enter),
                Some("\r"),
                &ModifiersState::ALT
            ),
            Some(vec![0x1b, b'\r'])
        );
    }

    #[test]
    fn alt_uses_modifierless_base_for_option_chars() {
        let composed: Key = Key::Character("å".into());
        let base: Key = Key::Character("a".into());
        let out = map_key(
            &composed,
            &base,
            None,
            None,
            KeyLocation::Standard,
            true,
            &ModifiersState::ALT,
            false,
            false,
            &cfg(),
        );
        assert_eq!(out, Some(vec![0x1b, b'a']));
    }

    #[test]
    fn cursor_app_sends_ss3_for_plain_arrows() {
        let up = Key::Named(NamedKey::ArrowUp);
        let out = map_key(
            &up,
            &up,
            None,
            None,
            KeyLocation::Standard,
            true,
            &ModifiersState::empty(),
            true,
            false,
            &cfg(),
        );
        assert_eq!(out, Some(b"\x1bOA".to_vec()));
        // Modified arrows stay CSI even in app mode.
        let out = map_key(
            &up,
            &up,
            None,
            None,
            KeyLocation::Standard,
            true,
            &ModifiersState::SHIFT,
            true,
            false,
            &cfg(),
        );
        assert_eq!(out, Some(b"\x1b[1;2A".to_vec()));
    }

    #[test]
    fn keypad_app_sends_ss3() {
        let one: Key = Key::Character("1".into());
        let out = map_key(
            &one,
            &one,
            Some("1"),
            Some("1"),
            KeyLocation::Numpad,
            true,
            &ModifiersState::empty(),
            false,
            true,
            &cfg(),
        );
        assert_eq!(out, Some(b"\x1bOq".to_vec()));
        // Normal mode passes ASCII through.
        let out = map_key(
            &one,
            &one,
            Some("1"),
            Some("1"),
            KeyLocation::Numpad,
            true,
            &ModifiersState::empty(),
            false,
            false,
            &cfg(),
        );
        assert_eq!(out, Some(b"1".to_vec()));
        // Keypad Enter in app mode is SS3 M.
        let enter = Key::Named(NamedKey::Enter);
        let out = map_key(
            &enter,
            &enter,
            Some("\r"),
            Some("\r"),
            KeyLocation::Numpad,
            true,
            &ModifiersState::empty(),
            false,
            true,
            &cfg(),
        );
        assert_eq!(out, Some(b"\x1bOM".to_vec()));
    }

    #[test]
    fn super_is_ignored() {
        let a: Key = Key::Character("a".into());
        assert_eq!(plain(&a, Some("a"), &ModifiersState::SUPER), None);
    }

    #[test]
    fn prompt_jump_shortcuts_and_cmd_shift_copy_separation() {
        let mut cfg = cfg();
        let up = Key::Named(NamedKey::ArrowUp);
        let down = Key::Named(NamedKey::ArrowDown);
        let sup = ModifiersState::SUPER;
        let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
        let sup_shift = ModifiersState::SUPER | ModifiersState::SHIFT;

        assert_eq!(
            prompt_jump_shortcut(&up, &sup, &cfg),
            Some(PromptJump::Prev)
        );
        assert_eq!(
            prompt_jump_shortcut(&down, &sup, &cfg),
            Some(PromptJump::Next)
        );
        assert_eq!(prompt_jump_shortcut(&up, &sup_shift, &cfg), None);
        assert_eq!(
            prompt_jump_shortcut(&up, &(sup | ModifiersState::ALT), &cfg),
            None
        );

        cfg.prompt_jump_ctrl_shift = true;
        assert_eq!(
            prompt_jump_shortcut(&up, &ctrl_shift, &cfg),
            Some(PromptJump::Prev)
        );
        assert_eq!(
            prompt_jump_shortcut(&down, &ctrl_shift, &cfg),
            Some(PromptJump::Next)
        );
        cfg.prompt_jump_super = false;
        assert_eq!(prompt_jump_shortcut(&up, &sup, &cfg), None);

        // `Cmd+Shift+C` stays free for Copy Command Output while `Cmd+C` and
        // `Ctrl+Shift+C` keep ordinary Copy.
        let c: Key = Key::Character("c".into());
        assert!(is_copy_shortcut(&c, &sup, &cfg));
        assert!(is_copy_shortcut(&c, &ctrl_shift, &cfg));
        assert!(!is_copy_shortcut(&c, &sup_shift, &cfg));
    }

    #[test]
    fn cmd_arrows_move_to_line_edges() {
        assert_eq!(
            plain(
                &Key::Named(NamedKey::ArrowLeft),
                None,
                &ModifiersState::SUPER
            ),
            Some(vec![0x01])
        );
        assert_eq!(
            plain(
                &Key::Named(NamedKey::ArrowRight),
                None,
                &ModifiersState::SUPER
            ),
            Some(vec![0x05])
        );
        // Cmd+Up/Down stay ignored.
        assert_eq!(
            plain(&Key::Named(NamedKey::ArrowUp), None, &ModifiersState::SUPER),
            None
        );
    }

    #[test]
    fn cmd_backspace_kills_to_line_start() {
        assert_eq!(
            plain(
                &Key::Named(NamedKey::Backspace),
                Some("\x7f"),
                &ModifiersState::SUPER
            ),
            Some(vec![0x15])
        );
    }

    #[test]
    fn mouse_sgr_press_and_release() {
        let none = ModifiersState::empty();
        // col 0,row 0 -> 1;1, left press Cb=0, suffix M.
        assert_eq!(
            encode_mouse_press(MouseButton::Left, 0, 0, &none, true),
            Some(b"\x1b[<0;1;1M".to_vec())
        );
        // SGR release encodes the released button (0/1/2) with suffix m.
        assert_eq!(
            encode_mouse_release(MouseButton::Left, 1, 2, &none, true),
            Some(b"\x1b[<0;2;3m".to_vec())
        );
        assert_eq!(
            encode_mouse_release(MouseButton::Middle, 1, 2, &none, true),
            Some(b"\x1b[<1;2;3m".to_vec())
        );
        assert_eq!(
            encode_mouse_release(MouseButton::Right, 1, 2, &none, true),
            Some(b"\x1b[<2;2;3m".to_vec())
        );
        // Right press at 10,5 -> 11;6.
        assert_eq!(
            encode_mouse_press(MouseButton::Right, 10, 5, &none, true),
            Some(b"\x1b[<2;11;6M".to_vec())
        );
        // Unsupported buttons drop on release too.
        assert_eq!(
            encode_mouse_release(MouseButton::Back, 0, 0, &none, true),
            None
        );
    }

    #[test]
    fn mouse_legacy_press_and_release() {
        let none = ModifiersState::empty();
        // Left at 0,0: Cb=0+32=32(' '), Cx=33('!'), Cy=33.
        assert_eq!(
            encode_mouse_press(MouseButton::Left, 0, 0, &none, false),
            Some(vec![0x1b, b'[', b'M', 32, 33, 33])
        );
        // Legacy X10 release has no per-button code and uses Cb=3+32=35('#').
        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            assert_eq!(
                encode_mouse_release(button, 1, 2, &none, false),
                Some(vec![0x1b, b'[', b'M', 35, 34, 35])
            );
        }
        assert_eq!(
            encode_mouse_release(MouseButton::Back, 1, 2, &none, false),
            None
        );
        // Out of range (>223) drops in legacy but still encodes SGR.
        assert_eq!(
            encode_mouse_press(MouseButton::Left, 300, 0, &none, false),
            None
        );
        assert_eq!(
            encode_mouse_release(MouseButton::Left, 300, 0, &none, false),
            None
        );
        assert!(encode_mouse_press(MouseButton::Left, 300, 0, &none, true).is_some());
        assert_eq!(
            encode_mouse_release(MouseButton::Left, 300, 0, &none, true),
            Some(b"\x1b[<0;301;1m".to_vec())
        );
    }

    #[test]
    fn mouse_modifiers_shift_and_ctrl() {
        let shift = ModifiersState::SHIFT;
        let ctrl = ModifiersState::CONTROL;
        let none = ModifiersState::empty();
        // Shift adds 4: left press Cb=4, left release Cb=4.
        assert_eq!(
            encode_mouse_press(MouseButton::Left, 0, 0, &shift, true),
            Some(b"\x1b[<4;1;1M".to_vec())
        );
        assert_eq!(
            encode_mouse_release(MouseButton::Left, 0, 0, &shift, true),
            Some(b"\x1b[<4;1;1m".to_vec())
        );
        // Ctrl adds 16: left press Cb=16, right release Cb=18.
        assert_eq!(
            encode_mouse_press(MouseButton::Left, 0, 0, &ctrl, true),
            Some(b"\x1b[<16;1;1M".to_vec())
        );
        assert_eq!(
            encode_mouse_release(MouseButton::Right, 0, 0, &ctrl, true),
            Some(b"\x1b[<18;1;1m".to_vec())
        );
        assert_eq!(mouse_modifier_bits(&none), 0);
        assert_eq!(mouse_modifier_bits(&shift), 4);
    }

    #[test]
    fn mouse_drag_hover_and_wheel() {
        let none = ModifiersState::empty();
        // Left drag: 0+32=32.
        assert_eq!(
            encode_mouse_drag(0, 4, 2, &none, true),
            Some(b"\x1b[<32;5;3M".to_vec())
        );
        // Hover: 35.
        assert_eq!(
            encode_mouse_hover(4, 2, &none, true),
            Some(b"\x1b[<35;5;3M".to_vec())
        );
        // Wheel up 64 / down 65.
        assert_eq!(
            encode_mouse_wheel(true, 0, 0, &none, true),
            Some(b"\x1b[<64;1;1M".to_vec())
        );
        assert_eq!(
            encode_mouse_wheel(false, 0, 0, &none, true),
            Some(b"\x1b[<65;1;1M".to_vec())
        );
        // Unsupported buttons drop.
        assert_eq!(
            encode_mouse_press(MouseButton::Back, 0, 0, &none, true),
            None
        );
    }

    #[test]
    fn background_shortcuts_are_app_local_and_plain_ctrl_b_still_reaches_the_pty() {
        let cfg = InputConfig::default();
        let b = Key::Character("b".into());
        let ctrl = ModifiersState::CONTROL;
        let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
        let sup = ModifiersState::SUPER;
        let sup_shift = ModifiersState::SUPER | ModifiersState::SHIFT;
        let ctrl_shift_alt = ctrl_shift | ModifiersState::ALT;

        assert!(is_background_tab_shortcut(&b, &sup, &cfg));
        assert!(is_background_tab_shortcut(&b, &ctrl_shift, &cfg));
        // Plain Ctrl+B is the tmux prefix, not a park shortcut.
        assert!(!is_background_tab_shortcut(&b, &ctrl, &cfg));
        assert!(!is_background_tab_shortcut(&b, &sup_shift, &cfg));
        assert!(is_peek_background_shortcut(&b, &sup_shift, &cfg));
        assert!(!is_peek_background_shortcut(&b, &ctrl_shift_alt, &cfg));

        // Consumed locally: no bytes reach the PTY.
        assert_eq!(plain(&b, Some("b"), &sup), None);
        assert_eq!(plain(&b, Some("b"), &sup_shift), None);
        assert_eq!(plain(&b, Some("b"), &ctrl_shift), None);
        // Plain Ctrl+B still maps to the control byte.
        assert_eq!(plain(&b, Some("b"), &ctrl), Some(vec![0x02]));

        // The opt-in AltGr-shaped fallback is honored when enabled.
        let opt_in = InputConfig {
            peek_ctrl_shift_alt: true,
            ..InputConfig::default()
        };
        assert!(is_peek_background_shortcut(&b, &ctrl_shift_alt, &opt_in));
        assert_eq!(
            map_key(
                &b,
                &b,
                Some("b"),
                Some("b"),
                KeyLocation::Standard,
                true,
                &ctrl_shift_alt,
                false,
                false,
                &opt_in,
            ),
            None
        );
    }

    #[test]
    fn zoom_shortcuts_cover_qwerty_azerty_numpad_and_preserve_ctrl_underscore() {
        let both = InputConfig {
            zoom_super: true,
            zoom_ctrl: true,
            ..InputConfig::default()
        };

        let sup = ModifiersState::SUPER;
        let sup_shift = ModifiersState::SUPER | ModifiersState::SHIFT;
        let ctrl = ModifiersState::CONTROL;
        let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
        let unid = PhysicalKey::Unidentified(NativeKeyCode::Unidentified);

        // Zoom in: `=`, `+`, Shift+=, and NumpadAdd.
        assert_eq!(
            zoom_shortcut(&Key::Character("=".into()), unid, &sup, &both),
            Some(ZoomAction::In)
        );
        assert_eq!(
            zoom_shortcut(&Key::Character("+".into()), unid, &sup_shift, &both),
            Some(ZoomAction::In)
        );
        assert_eq!(
            zoom_shortcut(&Key::Character("+".into()), unid, &ctrl_shift, &both),
            Some(ZoomAction::In)
        );
        assert_eq!(
            zoom_shortcut(
                &Key::Unidentified(winit::keyboard::NativeKey::Unidentified),
                PhysicalKey::Code(KeyCode::NumpadAdd),
                &sup,
                &both,
            ),
            Some(ZoomAction::In)
        );

        // Zoom out: `-` and NumpadSubtract without Shift; Shift+- (`Ctrl+_`) stays free for PTY.
        assert_eq!(
            zoom_shortcut(&Key::Character("-".into()), unid, &sup, &both),
            Some(ZoomAction::Out)
        );
        assert_eq!(
            zoom_shortcut(&Key::Character("-".into()), unid, &ctrl, &both),
            Some(ZoomAction::Out)
        );
        assert_eq!(
            zoom_shortcut(
                &Key::Unidentified(winit::keyboard::NativeKey::Unidentified),
                PhysicalKey::Code(KeyCode::NumpadSubtract),
                &ctrl,
                &both,
            ),
            Some(ZoomAction::Out)
        );
        assert_eq!(
            zoom_shortcut(&Key::Character("_".into()), unid, &ctrl_shift, &both),
            None
        );
        assert_eq!(
            zoom_shortcut(&Key::Character("-".into()), unid, &ctrl_shift, &both),
            None
        );
        // Ctrl+_ (0x1f) still reaches the PTY even when zoom_ctrl is enabled.
        assert_eq!(
            map_key(
                &Key::Character("_".into()),
                &Key::Character("-".into()),
                Some("\x1f"),
                Some("\x1f"),
                KeyLocation::Standard,
                true,
                &ctrl_shift,
                false,
                false,
                &both,
            ),
            Some(vec![0x1f])
        );
        // Active Ctrl zoom shortcuts never leak to the PTY.
        assert_eq!(
            map_key(
                &Key::Character("=".into()),
                &Key::Character("=".into()),
                Some("="),
                Some("="),
                KeyLocation::Standard,
                true,
                &ctrl,
                false,
                false,
                &both,
            ),
            None
        );
        assert_eq!(
            map_key(
                &Key::Character("0".into()),
                &Key::Character("0".into()),
                Some("0"),
                Some("0"),
                KeyLocation::Standard,
                true,
                &ctrl,
                false,
                false,
                &both,
            ),
            None
        );

        // Zoom reset: QWERTY `0`, AZERTY unshifted `à` on Digit0, AZERTY Shift+à (`0`), Numpad0.
        assert_eq!(
            zoom_shortcut(
                &Key::Character("0".into()),
                PhysicalKey::Code(KeyCode::Digit0),
                &sup,
                &both,
            ),
            Some(ZoomAction::Reset)
        );
        assert_eq!(
            zoom_shortcut(
                &Key::Character("à".into()),
                PhysicalKey::Code(KeyCode::Digit0),
                &sup,
                &both,
            ),
            Some(ZoomAction::Reset)
        );
        assert_eq!(
            zoom_shortcut(
                &Key::Character("0".into()),
                PhysicalKey::Code(KeyCode::Digit0),
                &sup_shift,
                &both,
            ),
            Some(ZoomAction::Reset)
        );
        // Shifted Digit0 producing `)` on QWERTY is NOT a zoom reset.
        assert_eq!(
            zoom_shortcut(
                &Key::Character(")".into()),
                PhysicalKey::Code(KeyCode::Digit0),
                &sup_shift,
                &both,
            ),
            None
        );
        assert_eq!(
            zoom_shortcut(
                &Key::Unidentified(winit::keyboard::NativeKey::Unidentified),
                PhysicalKey::Code(KeyCode::Numpad0),
                &ctrl,
                &both,
            ),
            Some(ZoomAction::Reset)
        );

        // Alt, both Ctrl+Super, or disabled flags never match.
        assert_eq!(
            zoom_shortcut(
                &Key::Character("=".into()),
                unid,
                &(sup | ModifiersState::ALT),
                &both,
            ),
            None
        );
        assert_eq!(
            zoom_shortcut(&Key::Character("=".into()), unid, &(sup | ctrl), &both),
            None
        );
        let mut off = both.clone();
        off.zoom_super = false;
        off.zoom_ctrl = false;
        assert_eq!(
            zoom_shortcut(&Key::Character("=".into()), unid, &sup, &off),
            None
        );
        assert_eq!(
            zoom_shortcut(&Key::Character("=".into()), unid, &ctrl, &off),
            None
        );
    }

    fn ch(s: &str) -> Key {
        Key::Character(s.into())
    }

    #[test]
    fn pane_shortcuts_on_cmd_split_focus_resize_zoom_and_equalize() {
        use crate::panes::Direction;
        let c = cfg();
        let sup = ModifiersState::SUPER;
        assert_eq!(
            pane_shortcut(&ch("d"), &sup, &c),
            Some(PaneShortcut::SplitRight)
        );
        assert_eq!(
            pane_shortcut(&ch("D"), &(sup | ModifiersState::SHIFT), &c),
            Some(PaneShortcut::SplitDown)
        );
        assert_eq!(
            pane_shortcut(
                &Key::Named(NamedKey::ArrowLeft),
                &(sup | ModifiersState::ALT),
                &c
            ),
            Some(PaneShortcut::Focus(Direction::Left))
        );
        assert_eq!(
            pane_shortcut(
                &Key::Named(NamedKey::ArrowDown),
                &(sup | ModifiersState::CONTROL),
                &c
            ),
            Some(PaneShortcut::Resize(Direction::Down))
        );
        assert_eq!(
            pane_shortcut(
                &Key::Named(NamedKey::Enter),
                &(sup | ModifiersState::SHIFT),
                &c
            ),
            Some(PaneShortcut::ToggleZoom)
        );
        assert_eq!(
            pane_shortcut(&ch("E"), &(sup | ModifiersState::SHIFT), &c),
            Some(PaneShortcut::Equalize)
        );
        // Plain Cmd+Up/Down stay prompt jumps; Cmd+Enter is untouched.
        assert_eq!(
            pane_shortcut(&Key::Named(NamedKey::ArrowUp), &sup, &c),
            None
        );
        assert_eq!(pane_shortcut(&Key::Named(NamedKey::Enter), &sup, &c), None);
        assert_eq!(
            pane_shortcut(&ch("d"), &(sup | ModifiersState::ALT), &c),
            None,
            "macOS composes Alt+letter"
        );
    }

    #[test]
    fn pane_shortcuts_off_cmd_use_ctrl_shift_without_stealing_plain_ctrl_keys() {
        use crate::panes::Direction;
        let mut c = cfg();
        c.panes_ctrl_shift = true;
        let cs = ModifiersState::CONTROL | ModifiersState::SHIFT;
        assert_eq!(
            pane_shortcut(&ch("D"), &cs, &c),
            Some(PaneShortcut::SplitRight)
        );
        assert_eq!(
            pane_shortcut(&ch("D"), &(cs | ModifiersState::ALT), &c),
            Some(PaneShortcut::SplitDown)
        );
        assert_eq!(
            pane_shortcut(
                &Key::Named(NamedKey::ArrowRight),
                &(ModifiersState::ALT | ModifiersState::SHIFT),
                &c
            ),
            Some(PaneShortcut::Focus(Direction::Right))
        );
        assert_eq!(
            pane_shortcut(
                &Key::Named(NamedKey::ArrowUp),
                &(cs | ModifiersState::ALT),
                &c
            ),
            Some(PaneShortcut::Resize(Direction::Up))
        );
        assert_eq!(
            pane_shortcut(&Key::Named(NamedKey::Enter), &cs, &c),
            Some(PaneShortcut::ToggleZoom)
        );
        assert_eq!(
            pane_shortcut(&ch("E"), &cs, &c),
            Some(PaneShortcut::Equalize)
        );
        // Plain Ctrl+D (EOF) and Ctrl+Shift+Up (prompt jump) pass through.
        assert_eq!(pane_shortcut(&ch("d"), &ModifiersState::CONTROL, &c), None);
        assert_eq!(pane_shortcut(&Key::Named(NamedKey::ArrowUp), &cs, &c), None);
        assert_eq!(pane_shortcut(&ch("d"), &ModifiersState::empty(), &c), None);
    }

    #[test]
    fn pane_shortcuts_follow_the_config_toggles_and_split_key() {
        let mut c = cfg();
        c.split_key = "k".into();
        assert_eq!(
            pane_shortcut(&ch("k"), &ModifiersState::SUPER, &c),
            Some(PaneShortcut::SplitRight)
        );
        assert_eq!(pane_shortcut(&ch("d"), &ModifiersState::SUPER, &c), None);
        c.panes_super = false;
        assert_eq!(pane_shortcut(&ch("k"), &ModifiersState::SUPER, &c), None);
        c.panes_ctrl_shift = false;
        assert_eq!(
            pane_shortcut(
                &ch("K"),
                &(ModifiersState::CONTROL | ModifiersState::SHIFT),
                &c
            ),
            None
        );
        assert!(PaneShortcut::SplitRight.ignores_repeat());
        assert!(!PaneShortcut::Focus(crate::panes::Direction::Left).ignores_repeat());
    }
}
