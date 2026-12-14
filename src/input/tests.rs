use super::*;
use crate::config::InputConfig;
use winit::event::ElementState;
use winit::keyboard::{KeyCode, ModifiersState};

fn cfg() -> InputConfig {
    InputConfig::default()
}

fn plain_input<'a>(
    logical_key: &'a Key,
    text: Option<&'a str>,
    modifiers: &'a ModifiersState,
    input_config: &'a InputConfig,
) -> KeyInput<'a> {
    KeyInput {
        logical_key,
        key_without_modifiers: logical_key,
        text,
        text_with_ctrl: text,
        location: KeyLocation::Standard,
        pressed: true,
        modifiers,
        cursor_app: false,
        keypad_app: false,
        input_config,
    }
}

fn plain(logical: &Key, text: Option<&str>, modifiers: &ModifiersState) -> Option<Vec<u8>> {
    let config = cfg();
    map_key(&plain_input(logical, text, modifiers, &config))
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
    let a = Key::Character("a".into());
    let config = cfg();
    let out = map_key(&KeyInput {
        pressed: false,
        ..plain_input(&a, Some("a"), &ModifiersState::empty(), &config)
    });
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
fn shortcut_modifier_matrix_preserves_copy_paste_and_tab_differences() {
    let mut cfg = cfg();
    cfg.prompt_jump_ctrl_shift = true;
    let c = Key::Character("C".into());
    let v = Key::Character("V".into());
    let w = Key::Character("W".into());
    let b = Key::Character("B".into());
    let up = Key::Named(NamedKey::ArrowUp);
    for bits in 0..16 {
        let mut mods = ModifiersState::empty();
        for (bit, flag) in [
            (1, ModifiersState::SHIFT),
            (2, ModifiersState::CONTROL),
            (4, ModifiersState::ALT),
            (8, ModifiersState::SUPER),
        ] {
            if bits & bit != 0 {
                mods |= flag;
            }
        }
        assert_eq!(is_copy_shortcut(&c, &mods, &cfg), matches!(bits, 3 | 8));
        assert_eq!(
            is_paste_shortcut(&v, &mods, &cfg),
            matches!(bits, 3 | 8 | 9)
        );
        assert_eq!(
            is_close_tab_shortcut(&w, &mods, &cfg),
            matches!(bits, 3 | 8)
        );
        assert_eq!(
            is_background_tab_shortcut(&b, &mods, &cfg),
            matches!(bits, 3 | 8)
        );
        assert_eq!(
            prompt_jump_shortcut(&up, &mods, &cfg),
            matches!(bits, 3 | 8).then_some(PromptJump::Prev)
        );
    }
}

#[test]
fn shortcut_custom_keys_and_disabled_bindings_are_respected() {
    let mut cfg = cfg();
    cfg.copy_key = "x".into();
    cfg.paste_key = "y".into();
    cfg.background_key = "z".into();
    cfg.copy_super = false;
    cfg.paste_ctrl_shift = false;
    cfg.close_tab_super = false;
    cfg.background_ctrl_shift = false;
    let sup = ModifiersState::SUPER;
    let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
    let x = Key::Character("X".into());
    let y = Key::Character("Y".into());
    let z = Key::Character("Z".into());
    assert!(!is_copy_shortcut(&x, &sup, &cfg));
    assert!(is_copy_shortcut(&x, &ctrl_shift, &cfg));
    assert!(is_paste_shortcut(&y, &sup, &cfg));
    assert!(!is_paste_shortcut(&y, &ctrl_shift, &cfg));
    assert!(!is_close_tab_shortcut(
        &Key::Character("w".into()),
        &sup,
        &cfg
    ));
    assert!(is_background_tab_shortcut(&z, &sup, &cfg));
    assert!(!is_background_tab_shortcut(&z, &ctrl_shift, &cfg));
    assert!(!is_background_tab_shortcut(
        &Key::Character("b".into()),
        &sup,
        &cfg
    ));
    cfg.copy_key = "Ä".into();
    assert!(is_copy_shortcut(
        &Key::Character("Ä".into()),
        &ctrl_shift,
        &cfg
    ));
    assert!(!is_copy_shortcut(
        &Key::Character("ä".into()),
        &ctrl_shift,
        &cfg
    ));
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
    let out = map_key(&plain_input(&one, Some("1"), &ModifiersState::SUPER, &cfg));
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
    let config = cfg();
    let out = map_key(&KeyInput {
        key_without_modifiers: &base,
        ..plain_input(&composed, None, &ModifiersState::ALT, &config)
    });
    assert_eq!(out, Some(vec![0x1b, b'a']));
}

#[test]
fn cursor_app_sends_ss3_for_plain_arrows() {
    let up = Key::Named(NamedKey::ArrowUp);
    let config = cfg();
    let out = map_key(&KeyInput {
        cursor_app: true,
        ..plain_input(&up, None, &ModifiersState::empty(), &config)
    });
    assert_eq!(out, Some(b"\x1bOA".to_vec()));
    // Modified arrows stay CSI even in app mode.
    let out = map_key(&KeyInput {
        cursor_app: true,
        ..plain_input(&up, None, &ModifiersState::SHIFT, &config)
    });
    assert_eq!(out, Some(b"\x1b[1;2A".to_vec()));
}

#[test]
fn keypad_app_sends_ss3() {
    let one: Key = Key::Character("1".into());
    let config = cfg();
    let out = map_key(&KeyInput {
        location: KeyLocation::Numpad,
        keypad_app: true,
        ..plain_input(&one, Some("1"), &ModifiersState::empty(), &config)
    });
    assert_eq!(out, Some(b"\x1bOq".to_vec()));
    // Normal mode passes ASCII through.
    let out = map_key(&KeyInput {
        location: KeyLocation::Numpad,
        ..plain_input(&one, Some("1"), &ModifiersState::empty(), &config)
    });
    assert_eq!(out, Some(b"1".to_vec()));
    // Keypad Enter in app mode is SS3 M.
    let enter = Key::Named(NamedKey::Enter);
    let out = map_key(&KeyInput {
        location: KeyLocation::Numpad,
        keypad_app: true,
        ..plain_input(&enter, Some("\r"), &ModifiersState::empty(), &config)
    });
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
        map_key(&plain_input(&b, Some("b"), &ctrl_shift_alt, &opt_in)),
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
    let underscore = Key::Character("_".into());
    let minus = Key::Character("-".into());
    assert_eq!(
        map_key(&KeyInput {
            key_without_modifiers: &minus,
            ..plain_input(&underscore, Some("\x1f"), &ctrl_shift, &both)
        }),
        Some(vec![0x1f])
    );
    // Active Ctrl zoom shortcuts never leak to the PTY.
    let eq = Key::Character("=".into());
    assert_eq!(map_key(&plain_input(&eq, Some("="), &ctrl, &both)), None);
    let zero = Key::Character("0".into());
    assert_eq!(map_key(&plain_input(&zero, Some("0"), &ctrl, &both)), None);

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
