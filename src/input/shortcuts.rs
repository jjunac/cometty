use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};

fn matches_character(key: &Key, expected: &str) -> bool {
    matches!(key, Key::Character(s) if s.eq_ignore_ascii_case(expected))
}

fn super_or_ctrl_shift(
    modifiers: &ModifiersState,
    super_enabled: bool,
    ctrl_enabled: bool,
) -> bool {
    !modifiers.alt_key()
        && ((super_enabled
            && modifiers.super_key()
            && !modifiers.control_key()
            && !modifiers.shift_key())
            || (ctrl_enabled
                && modifiers.control_key()
                && modifiers.shift_key()
                && !modifiers.super_key()))
}

/// Explicit-copy shortcut, gated by [`crate::config::InputConfig`].
pub fn is_copy_shortcut(
    logical_key: &Key,
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> bool {
    matches_character(logical_key, &config.copy_key)
        && super_or_ctrl_shift(modifiers, config.copy_super, config.copy_ctrl_shift)
}

/// Explicit-paste shortcut, gated by [`crate::config::InputConfig`].
pub fn is_paste_shortcut(
    logical_key: &Key,
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> bool {
    if !matches_character(logical_key, &config.paste_key) {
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
    if !matches_character(logical_key, &config.new_tab_key) {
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
    matches_character(logical_key, &config.close_tab_key)
        && super_or_ctrl_shift(
            modifiers,
            config.close_tab_super,
            config.close_tab_ctrl_shift,
        )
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
    matches_character(logical_key, &config.background_key)
        && super_or_ctrl_shift(
            modifiers,
            config.background_super,
            config.background_ctrl_shift,
        )
}

/// Peek toggle shortcut: `Cmd+Shift+B` (and the opt-in
/// `Ctrl+Shift+Alt+B` fallback, off by default because Ctrl+Alt is AltGr
/// on many layouts). Consumed locally, never reaches the PTY.
pub fn is_peek_background_shortcut(
    logical_key: &Key,
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> bool {
    if !matches_character(logical_key, &config.background_key) {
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

#[derive(Clone, Copy)]
enum PaneArrowAction {
    Focus,
    Resize,
}

/// Modifier-resolved pane command slots for the active shortcut scheme.
#[derive(Default)]
struct PaneChord {
    arrow: Option<PaneArrowAction>,
    split: Option<PaneShortcut>,
    layout: bool,
}

fn pane_chord(
    modifiers: &ModifiersState,
    config: &crate::config::InputConfig,
) -> Option<PaneChord> {
    let (ctrl, alt, shift, sup) = (
        modifiers.control_key(),
        modifiers.alt_key(),
        modifiers.shift_key(),
        modifiers.super_key(),
    );
    if config.panes_super && sup {
        return match (ctrl, alt, shift) {
            (false, true, false) => Some(PaneChord {
                arrow: Some(PaneArrowAction::Focus),
                ..PaneChord::default()
            }),
            (true, false, false) => Some(PaneChord {
                arrow: Some(PaneArrowAction::Resize),
                ..PaneChord::default()
            }),
            (false, false, false) => Some(PaneChord {
                split: Some(PaneShortcut::SplitRight),
                ..PaneChord::default()
            }),
            (false, false, true) => Some(PaneChord {
                split: Some(PaneShortcut::SplitDown),
                layout: true,
                ..PaneChord::default()
            }),
            _ => None,
        };
    }
    if config.panes_ctrl_shift && !sup && shift {
        return match (ctrl, alt) {
            (false, true) => Some(PaneChord {
                arrow: Some(PaneArrowAction::Focus),
                ..PaneChord::default()
            }),
            (true, false) => Some(PaneChord {
                split: Some(PaneShortcut::SplitRight),
                layout: true,
                ..PaneChord::default()
            }),
            (true, true) => Some(PaneChord {
                arrow: Some(PaneArrowAction::Resize),
                split: Some(PaneShortcut::SplitDown),
                ..PaneChord::default()
            }),
            _ => None,
        };
    }
    None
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

    let chord = pane_chord(modifiers, config)?;
    let arrow = |dir| match chord.arrow? {
        PaneArrowAction::Focus => Some(PaneShortcut::Focus(dir)),
        PaneArrowAction::Resize => Some(PaneShortcut::Resize(dir)),
    };
    match logical_key {
        Key::Named(NamedKey::ArrowLeft) => arrow(Direction::Left),
        Key::Named(NamedKey::ArrowRight) => arrow(Direction::Right),
        Key::Named(NamedKey::ArrowUp) => arrow(Direction::Up),
        Key::Named(NamedKey::ArrowDown) => arrow(Direction::Down),
        Key::Character(s) if s.eq_ignore_ascii_case(&config.split_key) => chord.split,
        Key::Named(NamedKey::Enter) => chord.layout.then_some(PaneShortcut::ToggleZoom),
        Key::Character(s) if s.eq_ignore_ascii_case("e") => {
            chord.layout.then_some(PaneShortcut::Equalize)
        }
        _ => None,
    }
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
    super_or_ctrl_shift(
        modifiers,
        config.prompt_jump_super,
        config.prompt_jump_ctrl_shift,
    )
    .then_some(dir)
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
