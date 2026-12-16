use super::hover::pointer_repaint;
use super::press::is_titlebar_double_click;
use super::selection::next_click_count;
use super::{ChromeHover, ClickState};
use crate::tabbar::StripTarget;
use std::time::{Duration, Instant};

fn mouse_app() -> (super::App, Vec<crate::pty::input::InputReceiver>) {
    let mut app = super::App::new(
        None,
        crate::theme::Theme::default(),
        crate::config::Config::default(),
        crate::app::AppStartup {
            config_path_override: None,
            cli_theme: None,
            config_corrupt: false,
        },
        std::sync::Arc::new(std::sync::Mutex::new(crate::logbuf::LogBuffer::new(10))),
    );
    let mut inputs = Vec::new();
    for id in [37, 91] {
        let (pty, _, input) = crate::pty::test_support::session();
        let mut terminal = crate::term::Terminal::new(20, 2, crate::theme::Theme::default());
        terminal.feed(b"one\r\ntwo\r\nthree\r\nfour\r\n");
        app.tabs.push(crate::app::Tab::new(id, terminal, pty));
        inputs.push(input);
    }
    (app, inputs)
}

#[test]
fn tab_drag_activates_once_and_captures_motion_wheel_other_presses_and_release() {
    use winit::event::{ElementState, MouseButton, MouseScrollDelta};
    let (mut app, inputs) = mouse_app();
    app.tabs[1].selecting = true;
    app.tabs[1].selection = Some(crate::selection::Selection::new(
        crate::selection::CellPos { x: 0, y: 1 },
    ));
    app.tab_drag
        .begin(Some((91, [100.0, 5.0, 200.0, 35.0])), [150.0, 20.0]);
    app.on_cursor_moved(154.0, 20.0);
    assert_eq!(app.active, 0, "jitter is still a click");
    app.on_cursor_moved(170.0, 100.0);
    assert_eq!(app.tabs[app.active].id, 91);
    app.on_mouse_input(MouseButton::Right, ElementState::Pressed);
    assert_eq!(
        app.mouse_pressed, 0,
        "chrome presses do not become terminal buttons"
    );
    app.on_wheel(MouseScrollDelta::LineDelta(0.0, 3.0), false);
    assert_eq!(
        app.tabs[1].terminal.scroll_offset(),
        0,
        "wheel over the captured grid does not scroll it"
    );
    app.on_mouse_input(MouseButton::Left, ElementState::Released);
    assert!(
        app.tabs[1].selecting,
        "a strip release does not finalize a terminal selection"
    );
    assert!(inputs.iter().all(|input| input.try_recv().is_err()));
    assert!(!app.tab_drag.captures_pointer());
    assert!(app.terminal_owns_keyboard());
    app.on_ime(&winit::event::Ime::Commit("é".into()));
    assert_eq!(inputs[1].try_recv().unwrap(), "é".as_bytes());
    assert!(inputs[0].try_recv().is_err());
}

#[test]
fn cancelled_drag_keeps_its_release_guard_across_escape_or_focus_loss() {
    use winit::event::{ElementState, MouseButton};
    for lose_focus in [false, true] {
        let (mut app, inputs) = mouse_app();
        app.tab_drag
            .begin(Some((91, [100.0, 5.0, 200.0, 35.0])), [150.0, 20.0]);
        app.on_cursor_moved(350.0, 20.0);
        app.tabs[1].selecting = true;
        if lose_focus {
            app.on_focused(false);
            assert!(!app.tab_drag.captures_pointer());
            app.on_focused(true);
        } else {
            assert!(app.cancel_tab_drag());
            assert!(app.tab_drag.captures_pointer());
        }
        assert_eq!(app.tab_drag.source(), None);
        app.on_mouse_input(MouseButton::Left, ElementState::Released);
        assert!(
            app.tabs[1].selecting,
            "cancelled release still belongs to the strip"
        );
        assert!(inputs.iter().all(|input| input.try_recv().is_err()));
        assert!(app.tab_drag.suppress_clicks());
    }
}

#[test]
fn lone_foreground_press_captures_release_without_cancelling_the_click_or_losing_input() {
    use winit::event::{ElementState, MouseButton};
    for background_count in [1, 3] {
        let (mut app, inputs) = mouse_app();
        app.park_tab(91);
        for i in 1..background_count {
            let (pty, _, _) = crate::pty::test_support::session();
            let mut tab = crate::app::Tab::new(
                100 + i,
                crate::term::Terminal::new(20, 2, crate::theme::Theme::default()),
                pty,
            );
            tab.background = true;
            app.tabs.push(tab);
        }
        app.peek_background_tab(91);
        assert_eq!(app.foreground_count(), 1);
        assert_eq!(app.background_count(), background_count as usize);
        // Use the same model rule as the native mouse press, rather than
        // the widget harness's independent foreground-label count.
        let source = app
            .can_drag_tab(37)
            .then_some((37, [100.0, 5.0, 200.0, 35.0]));
        app.tab_drag.begin(source, [150.0, 20.0]);
        app.reconcile_tab_drag();
        assert_eq!(app.tab_drag.source(), None);
        assert!(app.tab_drag.captures_pointer());
        app.on_cursor_moved(152.0, 20.0);
        app.on_mouse_input(MouseButton::Left, ElementState::Released);
        assert!(!app.tab_drag.suppress_clicks());
        assert!(!app.tab_drag.captures_pointer());
        assert!(inputs.iter().all(|input| input.try_recv().is_err()));

        // Apply the strip's selected stable ID as redraw does. Leaving
        // the peek must keep the background task parked and route input
        // to the foreground terminal again.
        app.switch_tab(app.tab_index(37).unwrap());
        assert!(!app.is_peeking());
        assert_eq!(app.tabs[app.active].id, 37);
        assert!(app.tabs[app.tab_index(91).unwrap()].background);
        assert!(app.terminal_owns_keyboard());
        app.on_ime(&winit::event::Ime::Commit("é".into()));
        assert_eq!(inputs[0].try_recv().unwrap(), "é".as_bytes());
        assert!(inputs[1].try_recv().is_err());
    }
}

#[test]
fn pointer_motion_repaints_only_when_chrome_under_it_can_change() {
    use ChromeHover::*;
    let tab = |i| Strip(StripTarget::Tab(i));
    let close = |i| Strip(StripTarget::Close(i));
    let park = |i| Strip(StripTarget::Park(i));
    // Moving over the grid: no frames, whatever the position.
    assert!(!pointer_repaint(None, None, false));
    // Within one tab, × or `+`, or along the visible scrollbar: nothing
    // changes on screen. Entering, switching and leaving do.
    for steady in [
        tab(1),
        close(1),
        park(1),
        Strip(StripTarget::NewTab),
        Scrollbar,
        Divider(crate::panes::Axis::Columns),
        Divider(crate::panes::Axis::Rows),
    ] {
        assert!(!pointer_repaint(steady, steady, false), "{steady:?}");
        assert!(pointer_repaint(None, steady, false), "enter {steady:?}");
        assert!(
            pointer_repaint(steady, None, false),
            "exit frame {steady:?}"
        );
    }
    assert!(pointer_repaint(tab(0), tab(1), false));
    assert!(pointer_repaint(tab(1), close(1), false));
    assert!(pointer_repaint(tab(1), park(1), false));
    assert!(pointer_repaint(park(1), tab(1), false));
    assert!(pointer_repaint(Scrollbar, tab(0), false));
    // Sliding from one divider orientation to the other is a change too.
    assert!(pointer_repaint(
        Divider(crate::panes::Axis::Columns),
        Divider(crate::panes::Axis::Rows),
        false
    ));
    // The find bar, popovers, tab context menu, and open panels have
    // per-widget hover: every move.
    for busy in [SearchBar, Popover, TabMenu, Panel] {
        assert!(pointer_repaint(busy, busy, false));
        assert!(pointer_repaint(busy, None, false));
    }
    // A drag egui owns (scrollbar thumb, panel window) follows every move,
    // even over the grid.
    assert!(pointer_repaint(None, None, true));
    assert!(pointer_repaint(Scrollbar, Scrollbar, true));
}

#[test]
fn update_notice_hover_repaints_only_when_its_target_changes() {
    use crate::renderer::update_ui::NoticeTarget::{self, *};
    let notice = ChromeHover::UpdateNotice;
    let all: [NoticeTarget; 4] = [Body, Restart, Later, Open];
    for target in all {
        // Steady over one target: no frame.
        assert!(!pointer_repaint(notice(target), notice(target), false));
        // Entering from the grid or another chrome element: one frame.
        assert!(pointer_repaint(ChromeHover::None, notice(target), false));
        assert!(pointer_repaint(
            ChromeHover::Scrollbar,
            notice(target),
            false
        ));
        // Leaving to the grid: one frame to clear the hover, then none.
        assert!(pointer_repaint(notice(target), ChromeHover::None, false));
        assert!(!pointer_repaint(
            ChromeHover::None,
            ChromeHover::None,
            false
        ));
        for other in all.into_iter().filter(|&t| t != target) {
            assert!(
                pointer_repaint(notice(target), notice(other), false),
                "{target:?} -> {other:?}"
            );
        }
    }
}

#[test]
fn confirm_close_modal_gates_hover_and_blocks_grid_presses_wheel_and_focus_dismissal() {
    use crate::renderer::confirm_ui::ConfirmTarget::*;
    use winit::event::{ElementState, MouseButton, MouseScrollDelta};

    let confirm = ChromeHover::ConfirmClose;
    for steady in [Backdrop, Body, Cancel, Confirm] {
        assert!(!pointer_repaint(confirm(steady), confirm(steady), false));
        assert!(pointer_repaint(ChromeHover::None, confirm(steady), false));
    }
    assert!(pointer_repaint(confirm(Body), confirm(Cancel), false));
    assert!(pointer_repaint(confirm(Cancel), confirm(Confirm), false));
    assert!(pointer_repaint(confirm(JobList), confirm(JobList), false));

    let (mut app, inputs) = mouse_app();
    app.tabs[0].running = true;
    app.tabs[0]
        .terminal
        .feed(b"\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h");
    assert!(!app.request_quit(false));
    assert!(app.confirm_close.is_some());

    // Presses and wheel never reach PTY or local selection/scroll.
    app.route_mouse_input_at(
        MouseButton::Left,
        ElementState::Pressed,
        None,
        Some((2, 0)),
        Some((2, 0)),
    );
    app.on_wheel(MouseScrollDelta::LineDelta(0.0, 3.0), false);
    assert_eq!(app.mouse_pressed, 0);
    assert!(app.tabs[0].selection.is_none());
    assert_eq!(app.tabs[0].terminal.scroll_offset(), 0);
    assert!(inputs[0].try_recv().is_err());

    // Focus loss preserves the confirmation modal.
    app.on_focused(false);
    assert!(app.confirm_close.is_some());
}

#[test]
fn settings_blocks_new_terminal_presses_but_completes_existing_gestures() {
    use winit::event::{ElementState, MouseButton};

    let (mut app, inputs) = mouse_app();
    let cell = Some((2, 0));
    let route = |app: &mut super::App, state| {
        app.route_mouse_input_at(MouseButton::Left, state, None, cell, cell);
    };
    app.settings.open = true;
    route(&mut app, ElementState::Pressed);
    assert!(!app.tabs[0].selecting);
    assert!(app.tabs[0].selection.is_none());

    app.tabs[0].terminal.feed(b"\x1b[?1000h\x1b[?1006h");
    route(&mut app, ElementState::Pressed);
    assert!(inputs[0].try_recv().is_err());
    assert_eq!(app.mouse_pressed, 0);

    app.settings.open = false;
    route(&mut app, ElementState::Pressed);
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;3;1M");

    app.settings.open = true;
    route(&mut app, ElementState::Released);
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;3;1m");
    assert_eq!(app.mouse_pressed, 0);
}

#[test]
fn presses_on_the_update_notice_are_chrome() {
    use crate::renderer::update_ui::NoticeTarget;
    use winit::event::{ElementState, MouseButton};
    let (mut app, inputs) = mouse_app();
    for target in [
        NoticeTarget::Body,
        NoticeTarget::Restart,
        NoticeTarget::Later,
        NoticeTarget::Open,
    ] {
        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            app.route_mouse_input_at(button, ElementState::Pressed, Some(target), None, None);
            assert_eq!(
                app.mouse_pressed, 0,
                "{target:?} {button:?} is no grid press"
            );
            assert!(!app.link_press);
            app.route_mouse_input_at(button, ElementState::Released, Some(target), None, None);
            assert_eq!(app.mouse_pressed, 0);
        }
    }
    assert!(
        app.tabs
            .iter()
            .all(|t| !t.selecting && t.selection.is_none())
    );
    assert!(inputs.iter().all(|input| input.try_recv().is_err()));

    // Control: the same press off the notice is a terminal press, and a
    // drag that ends over the notice still finishes its selection.
    app.route_mouse_input_at(MouseButton::Left, ElementState::Pressed, None, None, None);
    assert_eq!(app.mouse_pressed, 1);
    app.tabs[0].selecting = true;
    app.route_mouse_input_at(
        MouseButton::Left,
        ElementState::Released,
        Some(NoticeTarget::Later),
        None,
        None,
    );
    assert_eq!(app.mouse_pressed, 0);
    assert!(!app.tabs[0].selecting, "release finalizes the drag");
}

#[test]
fn sgr_click_reports_released_button_and_suppresses_same_cell_drag_jitter() {
    use winit::event::{ElementState, MouseButton};
    let (mut app, inputs) = mouse_app();
    // Enable 1000/1002/1003 + 1006 SGR tracking, matching OpenTUI / opencode.
    app.tabs[0]
        .terminal
        .feed(b"\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h");

    for (button, code) in [
        (MouseButton::Left, 0),
        (MouseButton::Middle, 1),
        (MouseButton::Right, 2),
    ] {
        app.route_mouse_input_at(
            button,
            ElementState::Pressed,
            None,
            Some((4, 1)),
            Some((4, 1)),
        );
        assert_eq!(
            inputs[0].try_recv().unwrap(),
            format!("\x1b[<{code};5;2M").into_bytes()
        );
        // Subpixel motion inside the same cell must not emit a drag report.
        assert!(app.route_mouse_motion_at(Some((4, 1))));
        assert!(
            inputs[0].try_recv().is_err(),
            "same-cell jitter after {button:?} press must not emit a drag"
        );
        app.route_mouse_input_at(
            button,
            ElementState::Released,
            None,
            Some((4, 1)),
            Some((4, 1)),
        );
        assert_eq!(
            inputs[0].try_recv().unwrap(),
            format!("\x1b[<{code};5;2m").into_bytes()
        );
        // Same-cell jitter right after release must not emit a redundant hover.
        assert!(app.route_mouse_motion_at(Some((4, 1))));
        assert!(inputs[0].try_recv().is_err());
        // Leaving the cell reports hover immediately.
        assert!(app.route_mouse_motion_at(Some((5, 1))));
        assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<35;6;2M");
    }
}

#[test]
fn sgr_drag_emits_only_after_leaving_press_cell_and_handles_off_grid_release() {
    use winit::event::{ElementState, MouseButton};
    let (mut app, inputs) = mouse_app();
    app.tabs[0].terminal.feed(b"\x1b[?1002h\x1b[?1006h");

    app.route_mouse_input_at(
        MouseButton::Left,
        ElementState::Pressed,
        None,
        Some((3, 0)),
        Some((3, 0)),
    );
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;4;1M");
    // Staying in (3, 0): no drag.
    assert!(app.route_mouse_motion_at(Some((3, 0))));
    assert!(inputs[0].try_recv().is_err());
    // Moving to (4, 0): drag reported once; repeating (4, 0) deduplicates.
    assert!(app.route_mouse_motion_at(Some((4, 0))));
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<32;5;1M");
    assert!(app.route_mouse_motion_at(Some((4, 0))));
    assert!(inputs[0].try_recv().is_err());
    // Release outside the grid uses the clamped edge cell (e.g. tab bar -> row 0).
    app.route_mouse_input_at(
        MouseButton::Left,
        ElementState::Released,
        None,
        None,
        Some((6, 0)),
    );
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;7;1m");

    // Release after cursor left the window altogether falls back to last reported cell.
    app.route_mouse_input_at(
        MouseButton::Left,
        ElementState::Pressed,
        None,
        Some((2, 1)),
        Some((2, 1)),
    );
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;3;2M");
    app.on_cursor_left();
    app.route_mouse_input_at(MouseButton::Left, ElementState::Released, None, None, None);
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;3;2m");
}

#[test]
fn mouse_reporting_pairs_presses_and_releases_across_shift_chrome_and_tabs() {
    use winit::event::{ElementState, MouseButton};
    use winit::keyboard::ModifiersState;
    let (mut app, inputs) = mouse_app();
    for tab in &mut app.tabs {
        tab.terminal.feed(b"\x1b[?1003h\x1b[?1006h");
    }

    // Unpaired release (e.g. press started on chrome or outside the window)
    // never emits a stray release to the PTY.
    app.route_mouse_input_at(
        MouseButton::Left,
        ElementState::Released,
        None,
        Some((2, 0)),
        Some((2, 0)),
    );
    assert!(inputs[0].try_recv().is_err());

    // Shift+press forces local selection; releasing Shift before releasing
    // Left must keep selecting and finalize locally without sending to PTY.
    app.modifiers = ModifiersState::SHIFT;
    app.route_mouse_input_at(
        MouseButton::Left,
        ElementState::Pressed,
        None,
        Some((1, 0)),
        Some((1, 0)),
    );
    assert!(app.tabs[0].selecting);
    assert!(inputs[0].try_recv().is_err());
    app.modifiers = ModifiersState::empty();
    assert!(!app.route_mouse_motion_at(Some((3, 0))));
    assert!(inputs[0].try_recv().is_err());
    app.route_mouse_input_at(
        MouseButton::Left,
        ElementState::Released,
        None,
        Some((3, 0)),
        Some((3, 0)),
    );
    assert!(!app.tabs[0].selecting);
    assert!(inputs[0].try_recv().is_err());

    // Press reported to PTY, then Shift held before release: matching
    // release still reaches the PTY so the app is not left stuck.
    app.route_mouse_input_at(
        MouseButton::Left,
        ElementState::Pressed,
        None,
        Some((2, 0)),
        Some((2, 0)),
    );
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;3;1M");
    app.modifiers = ModifiersState::SHIFT;
    app.route_mouse_input_at(
        MouseButton::Left,
        ElementState::Released,
        None,
        Some((2, 0)),
        Some((2, 0)),
    );
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<4;3;1m");
    app.modifiers = ModifiersState::empty();

    // Switching tabs while a button is held clears the pending release so
    // it never leaks to the newly active tab.
    app.route_mouse_input_at(
        MouseButton::Left,
        ElementState::Pressed,
        None,
        Some((2, 0)),
        Some((2, 0)),
    );
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;3;1M");
    app.switch_tab(1);
    app.route_mouse_input_at(
        MouseButton::Left,
        ElementState::Released,
        None,
        Some((2, 0)),
        Some((2, 0)),
    );
    assert!(inputs[0].try_recv().is_err());
    assert!(inputs[1].try_recv().is_err());
}

#[test]
fn sgr_multi_button_chord_reports_each_released_button_and_remaining_drag() {
    use winit::event::{ElementState, MouseButton};
    let (mut app, inputs) = mouse_app();
    app.tabs[0].terminal.feed(b"\x1b[?1002h\x1b[?1006h");

    app.route_mouse_input_at(
        MouseButton::Left,
        ElementState::Pressed,
        None,
        Some((1, 0)),
        Some((1, 0)),
    );
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;2;1M");
    app.route_mouse_input_at(
        MouseButton::Right,
        ElementState::Pressed,
        None,
        Some((1, 0)),
        Some((1, 0)),
    );
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<2;2;1M");
    // Release Left: reports button 0 release, while Right remains held.
    app.route_mouse_input_at(
        MouseButton::Left,
        ElementState::Released,
        None,
        Some((1, 0)),
        Some((1, 0)),
    );
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<0;2;1m");
    // Same-cell jitter does not drag yet; moving to (2, 0) drags with Right (34).
    assert!(app.route_mouse_motion_at(Some((1, 0))));
    assert!(inputs[0].try_recv().is_err());
    assert!(app.route_mouse_motion_at(Some((2, 0))));
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<34;3;1M");
    // Release Right: reports button 2 release.
    app.route_mouse_input_at(
        MouseButton::Right,
        ElementState::Released,
        None,
        Some((2, 0)),
        Some((2, 0)),
    );
    assert_eq!(inputs[0].try_recv().unwrap(), b"\x1b[<2;3;1m");
}

#[test]
fn titlebar_double_click_needs_a_prior_press() {
    let now = Instant::now();
    assert!(!is_titlebar_double_click(now, None, 400));
}

#[test]
fn titlebar_double_click_within_threshold() {
    let first = Instant::now();
    let second = first + Duration::from_millis(200);
    assert!(is_titlebar_double_click(second, Some(first), 400));
}

#[test]
fn titlebar_double_click_outside_threshold() {
    let first = Instant::now();
    let second = first + Duration::from_millis(401);
    assert!(!is_titlebar_double_click(second, Some(first), 400));
}

fn click_at(time: Instant, pos: (usize, usize), count: u8) -> ClickState {
    ClickState { time, pos, count }
}

#[test]
fn click_chain_single_double_triple() {
    let t0 = Instant::now();
    assert_eq!(next_click_count(t0, None, (5, 2), 400), 1);
    let t1 = t0 + Duration::from_millis(100);
    assert_eq!(
        next_click_count(t1, Some(click_at(t0, (5, 2), 1)), (5, 2), 400),
        2
    );
    // Third press anywhere on the same row counts as triple.
    let t2 = t1 + Duration::from_millis(100);
    assert_eq!(
        next_click_count(t2, Some(click_at(t1, (5, 2), 2)), (9, 2), 400),
        3
    );
    // Fourth press on the same row counts as quadruple-click (command output).
    let t3 = t2 + Duration::from_millis(100);
    assert_eq!(
        next_click_count(t3, Some(click_at(t2, (9, 2), 3)), (4, 2), 400),
        4
    );
    // Fifth press restarts the chain.
    let t4 = t3 + Duration::from_millis(100);
    assert_eq!(
        next_click_count(t4, Some(click_at(t3, (4, 2), 4)), (4, 2), 400),
        1
    );
}

#[test]
fn click_chain_resets_on_timeout_or_move() {
    let t0 = Instant::now();
    let late = t0 + Duration::from_millis(401);
    assert_eq!(
        next_click_count(late, Some(click_at(t0, (5, 2), 1)), (5, 2), 400),
        1
    );
    let t1 = t0 + Duration::from_millis(50);
    // Different cell breaks a double.
    assert_eq!(
        next_click_count(t1, Some(click_at(t0, (5, 2), 1)), (6, 2), 400),
        1
    );
    // Different row breaks a triple.
    assert_eq!(
        next_click_count(t1, Some(click_at(t0, (5, 2), 2)), (5, 3), 400),
        1
    );
}

#[test]
fn tab_menu_guards_and_outside_grid_dismiss_swallows_press_and_pty_mouse() {
    use winit::event::{ElementState, MouseButton, MouseScrollDelta};
    let (mut app, inputs) = mouse_app();
    app.tabs[0]
        .terminal
        .feed(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");

    // Opening requires settings closed, no active drag, and a live foreground tab.
    app.settings.open = true;
    assert!(!app.open_tab_menu_at(37, [120.0, 20.0]));
    app.settings.open = false;

    app.tab_drag
        .begin(Some((37, [100.0, 5.0, 200.0, 35.0])), [150.0, 20.0]);
    assert!(!app.open_tab_menu_at(37, [120.0, 20.0]));
    app.tab_drag = crate::tabbar::TabDrag::default();

    app.park_tab(91);
    assert!(!app.open_tab_menu_at(91, [120.0, 20.0]));
    assert!(!app.open_tab_menu_at(999, [120.0, 20.0]));

    // Opening closes the background popover.
    app.bg_popover_open = true;
    assert!(app.open_tab_menu_at(37, [120.0, 20.0]));
    assert!(!app.bg_popover_open);
    assert!(app.tab_menu.is_some());

    // Clicking the terminal grid dismisses the menu and swallows the click:
    // neither local selection nor PTY mouse reporting receives it.
    for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
        assert!(app.open_tab_menu_at(37, [120.0, 20.0]));
        app.route_mouse_input_at(
            button,
            ElementState::Pressed,
            None,
            Some((2, 0)),
            Some((2, 0)),
        );
        assert_eq!(app.tab_menu, None, "{button:?} outside press dismisses");
        assert_eq!(app.mouse_pressed, 0);
        assert!(!app.tabs[0].selecting);
        assert!(app.tabs[0].selection.is_none());
        assert!(inputs[0].try_recv().is_err());
        app.route_mouse_input_at(
            button,
            ElementState::Released,
            None,
            Some((2, 0)),
            Some((2, 0)),
        );
        assert!(inputs[0].try_recv().is_err());
    }

    // Focus loss and wheel outside the menu both dismiss it.
    assert!(app.open_tab_menu_at(37, [120.0, 20.0]));
    app.on_focused(false);
    assert_eq!(app.tab_menu, None);

    assert!(app.open_tab_menu_at(37, [120.0, 20.0]));
    app.on_wheel(MouseScrollDelta::LineDelta(0.0, 1.0), false);
    assert_eq!(app.tab_menu, None);
}

#[test]
fn prompt_gutter_hover_repaints_only_on_transitions() {
    use ChromeHover::*;
    assert!(!pointer_repaint(PromptGutter(1), PromptGutter(1), false));
    assert!(pointer_repaint(None, PromptGutter(1), false));
    assert!(pointer_repaint(PromptGutter(1), PromptGutter(2), false));
    assert!(pointer_repaint(PromptGutter(2), None, false));
    assert!(!pointer_repaint(None, None, false));
}

#[test]
fn gutter_click_and_quad_click_select_command_output_and_fallback_without_marks() {
    use winit::event::{ElementState, MouseButton};
    let (mut app, inputs) = mouse_app();
    app.tabs[0].terminal.resize(20, 5);
    app.tabs[0].terminal.clear_scrollback();
    app.tabs[0].terminal.feed(
        b"\x1bc\x1b]133;A\x07$ ls\r\n\x1b]133;C\x07alpha\r\nbeta\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ",
    );
    // Even with mouse reporting on, clicking the gutter selects output locally.
    app.tabs[0].terminal.feed(b"\x1b[?1000h\x1b[?1006h");
    app.route_mouse_input(
        MouseButton::Left,
        ElementState::Pressed,
        super::press::PointerHit {
            notice: None,
            cell: None,
            clamped_cell: None,
            gutter_row: Some(0),
        },
    );
    assert!(
        inputs[0].try_recv().is_err(),
        "gutter click never reports to PTY"
    );
    let sel = app.tabs[0].selection.expect("gutter click selected output");
    assert_eq!(sel.anchor.y, 1);
    assert_eq!(sel.active.y, 2);

    // Disable mouse reporting and test quadruple-click on output row 1.
    app.tabs[0].terminal.feed(b"\x1b[?1000l\x1b[?1006l");
    app.tabs[0].selection = None;
    app.last_click = None;
    for _ in 0..4 {
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Pressed,
            None,
            Some((1, 1)),
            Some((1, 1)),
        );
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Released,
            None,
            Some((1, 1)),
            Some((1, 1)),
        );
    }
    let quad = app.tabs[0].selection.expect("quad-click selected output");
    assert_eq!(quad.anchor.y, 1);
    assert_eq!(quad.active.y, 2);

    // Quad-clicking an unmarked idle prompt falls back to a fresh single click.
    app.tabs[0].selection = None;
    app.last_click = None;
    for _ in 0..4 {
        app.route_mouse_input_at(
            MouseButton::Left,
            ElementState::Pressed,
            None,
            Some((1, 3)),
            Some((1, 3)),
        );
    }
    assert_eq!(app.last_click.unwrap().count, 1);
}

fn drag_grid() -> crate::term::Terminal {
    let mut terminal = crate::term::Terminal::new(20, 3, crate::theme::Theme::default());
    terminal.feed(b"foo bar baz\r\nqux quux");
    terminal
}

#[test]
fn drag_selection_extends_by_char_word_and_line_in_both_directions() {
    use crate::selection::{CellPos, SelectMode};
    let terminal = drag_grid();
    let grid = terminal.grid();
    let cfg = crate::config::SelectionConfig::default();
    let at = |x, y| CellPos { x, y };
    let drag =
        |mode, anchor, col, g| super::selection::drag_selection(grid, mode, anchor, col, g, &cfg);

    assert_eq!(drag(SelectMode::Char, at(2, 0), 5, 1), (at(2, 0), at(5, 1)));
    assert_eq!(drag(SelectMode::Char, at(5, 1), 1, 0), (at(5, 1), at(1, 0)));

    // Same line: span both words, direction follows the drag.
    assert_eq!(drag(SelectMode::Word, at(1, 0), 5, 0), (at(0, 0), at(6, 0)));
    assert_eq!(drag(SelectMode::Word, at(5, 0), 1, 0), (at(6, 0), at(0, 0)));
    // Across lines: anchor word start/end to the far edge of the current word.
    assert_eq!(drag(SelectMode::Word, at(5, 0), 1, 1), (at(4, 0), at(2, 1)));
    assert_eq!(drag(SelectMode::Word, at(1, 1), 9, 0), (at(2, 1), at(8, 0)));

    // Lines: whole rows, trimmed at the lower line's end.
    assert_eq!(drag(SelectMode::Line, at(3, 0), 0, 1), (at(0, 0), at(7, 1)));
    assert_eq!(drag(SelectMode::Line, at(3, 1), 0, 0), (at(7, 1), at(0, 0)));
    assert_eq!(
        drag(SelectMode::Line, at(3, 0), 9, 0),
        (at(0, 0), at(10, 0))
    );
}

#[test]
fn button_bits_map_back_to_the_lowest_reported_button_base() {
    use winit::event::MouseButton;
    let bit = crate::input::mouse_button_bit;
    assert_eq!(bit(MouseButton::Left), Some(1));
    assert_eq!(bit(MouseButton::Middle), Some(2));
    assert_eq!(bit(MouseButton::Right), Some(4));
    for button in [
        MouseButton::Back,
        MouseButton::Forward,
        MouseButton::Other(7),
    ] {
        assert_eq!(bit(button), None, "{button:?}");
    }

    let (mut app, _inputs) = mouse_app();
    let active = app.tabs[app.active].id;
    for (buttons, base) in [
        (0, None),
        (1, Some(0)),
        (6, Some(1)),
        (4, Some(2)),
        (7, Some(0)),
    ] {
        app.mouse_reported = Some(super::ReportedMouse {
            tab: active,
            buttons,
            last_cell: (0, 0),
        });
        assert_eq!(app.reported_button_base(), base, "buttons {buttons:#b}");
    }
    app.mouse_reported = Some(super::ReportedMouse {
        tab: active + 1,
        buttons: 1,
        last_cell: (0, 0),
    });
    assert_eq!(app.reported_button_base(), None);
}
