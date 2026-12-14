use std::time::{Duration, Instant};

use crate::app::App;
use crate::config::{Config, TabbarConfig};
use crate::selection::{CellPos, Selection};
use crate::term::Terminal;

use super::label::*;
use super::model::*;

fn cfg() -> TabbarConfig {
    TabbarConfig::default()
}

fn app_with_tabs(count: usize) -> (App, Vec<crate::pty::input::InputReceiver>) {
    let mut config = Config::default();
    config.tabbar.title_format = "$tab".into();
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
    let mut inputs = Vec::new();
    for id in 0..count {
        let (pty, _, input) = crate::pty::test_support::session();
        let mut terminal = Terminal::new(20, 2, crate::theme::Theme::default());
        terminal.feed(format!("tab {id}\r\nhistory {id}\r\nscreen {id}").as_bytes());
        let mut tab = Tab::new(id as u64, terminal, pty);
        tab.selection = Some(Selection::new(CellPos { x: 1, y: 1 }));
        tab.search.focus_or_open();
        tab.search.query = id.to_string();
        {
            let pane = tab.focused_mut();
            pane.search.refresh(pane.terminal.grid());
        }
        app.tabs.push(tab);
        inputs.push(input);
    }
    app.next_tab_id = count as u64;
    (app, inputs)
}

#[test]
fn reorder_moves_the_whole_tab_without_switching_content_or_invalidating_views() {
    let (mut app, inputs) = app_with_tabs(5);
    app.active = 2;
    let active_id = app.tabs[2].id;
    let snapshot_version = app.tabs[2].terminal.grid().version;
    app.snapshots
        .entry(active_id)
        .or_default()
        .refresh(app.tabs[2].terminal.grid());
    let versions: Vec<_> = app
        .tabs
        .iter()
        .map(|tab| tab.terminal.grid().version)
        .collect();
    let views: Vec<_> = app
        .tabs
        .iter_mut()
        .map(|tab| {
            let pane = tab.focused_mut();
            pane.search.view(pane.terminal.grid()).unwrap()
        })
        .collect();
    app.pty_schedule
        .add_bytes(super::super::scheduling::MAX_DRAIN_BYTES);

    for movement in [
        crate::tabbar::TabMove { id: 0, to: 4 },
        crate::tabbar::TabMove { id: 2, to: 0 },
        crate::tabbar::TabMove { id: 4, to: 1 },
        crate::tabbar::TabMove { id: 2, to: 4 },
    ] {
        assert!(app.reorder_tab(movement));
        assert_eq!(app.tabs[app.active].id, active_id);
        assert_eq!(
            app.snapshots
                .get(&active_id)
                .map(|snapshot| snapshot.version),
            Some(snapshot_version)
        );
        assert!(
            app.pty_schedule.exhausted(Duration::ZERO),
            "a move cannot reset the shared turn budget"
        );
        for tab in &mut app.tabs {
            let id = tab.id as usize;
            assert_eq!(tab.terminal.grid().version, versions[id]);
            assert_eq!(tab.terminal.grid().scrollback_len(), 1);
            assert!(tab.selection.is_some());
            assert_eq!(tab.search.query, id.to_string());
            let pane = tab.focused_mut();
            let view = pane.search.view(pane.terminal.grid()).unwrap();
            assert!(
                std::sync::Arc::ptr_eq(&view, &views[id]),
                "search cache travels with the tab"
            );
        }
    }
    for tab in &app.tabs {
        assert!(tab.pty.write(vec![tab.id as u8]));
    }
    for (id, input) in inputs.iter().enumerate() {
        assert_eq!(
            input.try_recv().unwrap(),
            [id as u8],
            "transport stays attached to identity"
        );
    }
    let labels = app.tab_labels();
    for (index, label) in labels.iter().enumerate() {
        assert_eq!(label.id, app.tabs[index].id);
        assert_eq!(
            label.title,
            (index + 1).to_string(),
            "$tab follows committed order"
        );
    }
}

#[test]
fn reorder_ignores_noop_out_of_range_and_vanished_sources() {
    let (mut app, _) = app_with_tabs(3);
    app.active = 1;
    for movement in [
        crate::tabbar::TabMove { id: 1, to: 1 },
        crate::tabbar::TabMove { id: 1, to: 3 },
        crate::tabbar::TabMove { id: 99, to: 0 },
    ] {
        assert!(!app.reorder_tab(movement));
        assert_eq!(
            app.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert_eq!(app.active, 1);
    }
    app.tabs.clear();
    assert!(!app.reorder_tab(crate::tabbar::TabMove { id: 1, to: 0 }));
}

#[test]
fn parking_switches_to_a_neighbour_and_keeps_foreground_indices_dense() {
    let (mut app, _) = app_with_tabs(3);
    app.active = 1;
    app.park_tab(1);
    assert_eq!(
        app.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>(),
        [0, 2, 1]
    );
    assert_eq!(app.tabs[app.active].id, 0);
    assert_eq!(app.foreground_count(), 2);
    assert_eq!(app.background_count(), 1);
    assert_eq!(
        app.tab_labels()
            .iter()
            .map(|label| label.id)
            .collect::<Vec<_>>(),
        [0, 2]
    );
    let background = app.background_labels();
    assert_eq!(background.len(), 1);
    assert_eq!(background[0].id, 1);
    assert_eq!(background[0].title, "3", "$tab keeps the saved position");

    // Ctrl+Tab cycles the two remaining foreground tabs only.
    app.switch_relative(1);
    assert_eq!(app.tabs[app.active].id, 2);
    app.switch_relative(1);
    assert_eq!(app.tabs[app.active].id, 0);
}

#[test]
fn parking_button_targets_the_requested_tab_and_keeps_its_terminal_and_transport() {
    for active in [0, 1] {
        let (mut app, inputs) = app_with_tabs(3);
        app.active = active;
        let version = app.tabs[1].terminal.grid().version;
        let tab = &mut app.tabs[1];
        let pane = tab.focused_mut();
        let search = pane.search.view(pane.terminal.grid()).unwrap();
        app.park_tab_for_window(1);
        assert_eq!(app.tabs[app.active].id, 0);
        assert_eq!(app.foreground_count(), 2);
        assert_eq!(app.tabs[2].id, 1);
        assert!(app.tabs[2].background);
        let tab = &mut app.tabs[2];
        assert_eq!(tab.terminal.grid().version, version);
        assert_eq!(tab.terminal.grid().scrollback_len(), 1);
        assert!(tab.selection.is_some());
        assert_eq!(tab.search.query, "1");
        assert!(std::sync::Arc::ptr_eq(&search, &{
            let pane = tab.focused_mut();
            pane.search.view(pane.terminal.grid()).unwrap()
        }));
        assert!(inputs.iter().all(|input| input.try_recv().is_err()));
        assert!(tab.pty.write(b"same transport".to_vec()));
        assert_eq!(inputs[1].try_recv().unwrap(), b"same transport");
        assert!(inputs[0].try_recv().is_err());
        assert!(inputs[2].try_recv().is_err());
    }
}

#[test]
fn parking_button_during_a_peek_parks_its_target_without_unparking_the_preview() {
    let (mut app, _) = app_with_tabs(4);
    app.park_tab(3);
    app.peek_background_tab(3);
    app.park_tab_for_window(1);
    assert_eq!(app.tabs[app.active].id, 3);
    assert!(app.is_peeking());
    assert_eq!(app.foreground_count(), 2);
    assert_eq!(app.background_count(), 2);
    assert!(app.tabs[app.tab_index(1).unwrap()].background);
    assert!(app.tabs[app.tab_index(3).unwrap()].background);
    assert_eq!(app.focus_foreground_index(), 0);
    for id in [1, 3, 99] {
        app.park_tab_for_window(id);
        assert_eq!(app.tabs.len(), 4, "parked and vanished targets are no-ops");
        assert_eq!(app.tabs[app.active].id, 3);
    }
}

#[test]
fn parking_the_lone_foreground_tab_keeps_it_if_a_replacement_cannot_spawn() {
    for peeking in [false, true] {
        let (mut app, _) = app_with_tabs(2);
        app.park_tab(1);
        if peeking {
            app.peek_background_tab(1);
        }
        let active = app.tabs[app.active].id;
        let version = app.tabs[0].terminal.grid().version;
        // Headless App has no window/renderer for a replacement spawn.
        app.park_tab_for_window(0);
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.foreground_count(), 1);
        assert!(!app.tabs[0].background);
        assert_eq!(app.tabs[app.active].id, active);
        assert_eq!(app.tabs[0].terminal.grid().version, version);
        assert!(app.tabs[0].selection.is_some());
    }
}

#[test]
fn peek_shows_a_parked_tab_without_moving_it_and_ctrl_tab_returns_to_the_strip() {
    let (mut app, _) = app_with_tabs(2);
    let parked = app.tabs[1].id;
    app.active = 0;
    app.park_tab(parked);
    assert!(!app.is_peeking());
    app.toggle_peek_background();
    assert!(app.is_peeking());
    assert_eq!(app.tabs[app.active].id, parked);
    assert_eq!(app.foreground_count(), 1);
    assert!(app.tab_labels().iter().all(|label| label.id != parked));

    // Ctrl+Tab exits the peek and cycles the foreground strip.
    app.switch_relative(1);
    assert!(!app.is_peeking());
    assert_eq!(app.tabs[app.active].id, 0);

    app.peek_background_tab(parked);
    assert!(app.is_peeking());
    app.unpark_tab(parked);
    assert!(!app.is_peeking());
    assert_eq!(app.tabs[app.active].id, parked);
    assert_eq!(app.foreground_count(), 2);
    assert!(app.tabs.iter().all(|tab| !tab.background));
}

#[test]
fn closing_the_last_foreground_tab_promotes_a_parked_task_instead_of_quitting() {
    let (mut app, _) = app_with_tabs(2);
    let parked = app.tabs[1].id;
    app.active = 1;
    app.park_tab(parked);
    assert_eq!(app.foreground_count(), 1);
    // Closing the only visible tab must not kill the running task.
    assert!(!app.close_tab(0));
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tabs[0].id, parked);
    assert!(!app.tabs[0].background);
    assert_eq!(app.active, 0);
    assert_eq!(app.foreground_count(), 1);
}

#[test]
fn close_active_tab_closes_foreground_peeked_and_final_tabs() {
    let (mut app, _) = app_with_tabs(4);
    app.tabs[0].terminal.feed(b"\x1b]2;tab-zero\x07");
    app.tabs[1].terminal.feed(b"\x1b]2;tab-one\x07");
    app.tabs[2].terminal.feed(b"\x1b]2;tab-two\x07");
    app.tabs[3].terminal.feed(b"\x1b]2;tab-three\x07");
    app.park_tab(3);

    // Closing the rightmost foreground tab while a parked tab exists lands
    // on its foreground neighbour (tab 1), not tab 0 or the parked tab.
    app.switch_tab(2);
    assert!(!app.close_active_tab());
    assert!(!app.is_peeking());
    assert_eq!(app.tabs[app.active].id, 1);
    assert_eq!(app.window_title, "tab-one");

    // Peeking the sole parked tab: closing it returns to the last viewed
    // foreground tab (tab 0 here) rather than clamping to the last slot.
    app.switch_tab(0);
    app.peek_background_tab(3);
    app.bg_popover_open = true;
    assert!(!app.close_active_tab());
    assert!(!app.bg_popover_open);
    assert!(!app.is_peeking());
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs[app.active].id, 0);
    assert_eq!(app.window_title, "tab-zero");

    // Active foreground tab: closes it and focuses its neighbour.
    assert!(!app.close_active_tab());
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tabs[app.active].id, 1);
    assert_eq!(app.window_title, "tab-one");

    // Final remaining tab: returns true so the caller exits the event loop.
    assert!(app.close_active_tab());
    assert!(app.tabs.is_empty());
}

#[test]
fn reorder_and_drag_only_consider_foreground_tabs() {
    let (mut app, _) = app_with_tabs(3);
    app.park_tab(2);
    assert!(app.can_drag_tab(0));
    assert!(app.can_drag_tab(1));
    assert!(!app.can_drag_tab(2));
    assert!(!app.can_drag_tab(99));
    assert!(!app.reorder_tab(crate::tabbar::TabMove { id: 2, to: 0 }));
    assert!(app.reorder_tab(crate::tabbar::TabMove { id: 0, to: 1 }));
    assert_eq!(
        app.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>(),
        [1, 0, 2]
    );
    app.tab_drag
        .begin(Some((0, [100.0, 5.0, 200.0, 35.0])), [150.0, 20.0]);
    app.tab_drag.moved([350.0, 20.0]);
    app.reconcile_tab_drag();
    assert_eq!(app.tab_drag.source(), Some(0));
    app.park_tab(1);
    assert_eq!(app.foreground_count(), 1);
    assert!(
        !app.can_drag_tab(0),
        "parked tabs do not make the lone foreground draggable"
    );
    assert_eq!(app.tab_drag.source(), None);
    assert!(app.tab_drag.captures_pointer());
    assert!(app.tab_drag.release());
    assert!(
        app.tab_drag.suppress_clicks(),
        "an existing reorder still cancels safely"
    );
}

#[test]
fn job_state_distinguishes_a_prompt_from_a_foreground_task() {
    assert!(!job_is_running(None, Some(10)));
    assert!(!job_is_running(Some(10), Some(10)));
    assert!(job_is_running(Some(11), Some(10)));
    // Unknown shell: a known foreground group still counts as a job.
    assert!(job_is_running(Some(11), None));
}

#[test]
fn closing_a_neighbour_retains_the_drag_but_closing_its_source_cancels_it() {
    let (mut app, _) = app_with_tabs(4);
    app.tab_drag
        .begin(Some((2, [100.0, 5.0, 200.0, 35.0])), [150.0, 20.0]);
    app.tab_drag.moved([350.0, 20.0]);
    app.close_tab(0);
    assert_eq!(app.tab_drag.source(), Some(2));
    assert_eq!(app.tab_index(2), Some(1));
    app.close_tab(1);
    assert_eq!(app.tab_drag.source(), None);
    assert!(app.tab_drag.captures_pointer());
    assert!(app.tab_drag.release());
    assert!(app.tab_drag.suppress_clicks());
}

fn vars<'a>(
    title: &'a str,
    command: Option<&'a str>,
    cwd: Option<&'a str>,
    tab: usize,
) -> TitleVars<'a> {
    TitleVars {
        title,
        command,
        cwd,
        tab,
    }
}

#[test]
fn default_format_uses_command_and_cwd() {
    let cfg = cfg();
    assert_eq!(
        format_title(&vars("", Some("zsh"), Some("~/dev"), 0), &cfg),
        "zsh | ~/dev"
    );
    assert_eq!(
        format_title(&vars("", Some("cargo"), Some("~/dev/cometty"), 1), &cfg),
        "cargo | ~/dev/cometty"
    );
}

#[test]
fn cwd_prefers_osc7_while_a_job_is_foreground() {
    // An integrated `ssh` / nested shell reports its own directory.
    assert_eq!(
        preferred_cwd(Some("/remote"), Some("/local"), false),
        Some("/remote")
    );
    // Stock shell (no OSC 7): the shell's kernel cwd, never the job's.
    assert_eq!(preferred_cwd(None, Some("/local"), false), Some("/local"));
    assert_eq!(preferred_cwd(None, None, false), None);
}

#[test]
fn cwd_prefers_kernel_at_the_prompt() {
    // Live kernel query beats an OSC 7 left by an exited job.
    assert_eq!(
        preferred_cwd(Some("/stale"), Some("/local"), true),
        Some("/local")
    );
    // Kernel query unavailable: fall back to OSC 7.
    assert_eq!(
        preferred_cwd(Some("/reported"), None, true),
        Some("/reported")
    );
    assert_eq!(preferred_cwd(None, None, true), None);
}

#[test]
fn local_cwd_suppresses_remote_osc7_while_allowing_local() {
    // Remote SSH foreground job emitting remote OSC 7: suppress local
    // fallback so remote relative paths never resolve locally.
    assert_eq!(
        local_cwd_for(Some("/var/log"), false, Some("/Users/me/repo"), false),
        None
    );
    // Local foreground job emitting local OSC 7: prefer its directory.
    assert_eq!(
        local_cwd_for(Some("/Users/me/sub"), true, Some("/Users/me/repo"), false),
        Some("/Users/me/sub")
    );
    // Foreground job without OSC 7: use shell cwd.
    assert_eq!(
        local_cwd_for(None, true, Some("/Users/me/repo"), false),
        Some("/Users/me/repo")
    );
    // At prompt: shell cwd beats stale remote OSC 7; without kernel cwd
    // only local OSC 7 may be used.
    assert_eq!(
        local_cwd_for(Some("/var/log"), false, Some("/Users/me/repo"), true),
        Some("/Users/me/repo")
    );
    assert_eq!(local_cwd_for(Some("/var/log"), false, None, true), None);
    assert_eq!(
        local_cwd_for(Some("/Users/me/sub"), true, None, true),
        Some("/Users/me/sub")
    );
}

#[test]
fn title_liveness_requires_a_job_title_newer_than_the_prompt() {
    assert!(title_is_live(2, 1, false, "OC | fix"));
    assert!(!title_is_live(1, 1, false, "left behind"));
    assert!(!title_is_live(2, 1, true, "prompt title"));
    assert!(!title_is_live(2, 1, false, ""));
}

#[test]
fn job_is_running_with_prompt_combines_osc133_and_kernel_pgid() {
    use crate::prompt::PromptPhase::*;
    // No OSC 133: 100% kernel fallback.
    assert!(!job_is_running_with_prompt(
        Some(10),
        Some(10),
        Unknown,
        false
    ));
    assert!(job_is_running_with_prompt(
        Some(20),
        Some(10),
        Unknown,
        false
    ));
    assert!(!job_is_running_with_prompt(None, Some(10), Unknown, false));

    // Executing: always running, even for builtins (pgid == shell_pid) or non-Unix (None).
    assert!(job_is_running_with_prompt(
        Some(10),
        Some(10),
        Executing,
        true
    ));
    assert!(job_is_running_with_prompt(None, None, Executing, true));

    // Prompt drawing (A..B): always idle, even if an async prompt helper owns pgid.
    assert!(!job_is_running_with_prompt(
        Some(20),
        Some(10),
        Prompt,
        false
    ));
    assert!(!job_is_running_with_prompt(
        Some(20),
        Some(10),
        Prompt,
        true
    ));

    // Input / AfterCommand with full C/D lifecycle: idle even inside integrated SSH.
    assert!(!job_is_running_with_prompt(Some(20), Some(10), Input, true));
    assert!(!job_is_running_with_prompt(
        Some(20),
        Some(10),
        AfterCommand,
        true
    ));

    // Partial A/B-only shell (no C/D seen): still falls back to kernel pgid at Input.
    assert!(job_is_running_with_prompt(Some(20), Some(10), Input, false));
    assert!(!job_is_running_with_prompt(
        Some(10),
        Some(10),
        Input,
        false
    ));
}

#[test]
fn live_title_replaces_the_template_only_while_a_job_set_it() {
    let (mut app, _inputs) = app_with_tabs(1);
    let label = |app: &App| app.title_for_tab(0, &app.tabs[0]);
    // The shell titles its prompt: the template ("$tab") still applies.
    app.tabs[0].terminal.feed(b"\x1b]2;zsh: ~/dev\x07");
    app.tabs[0].foreground.title_baseline = app.tabs[0].terminal.title_version();
    assert_eq!(label(&app), "1");
    // A job without a title of its own keeps the template too.
    app.tabs[0].running = true;
    assert_eq!(label(&app), "1");
    app.tabs[0].terminal.feed(b"\x1b]2;OC | fix the bug\x07");
    assert_eq!(label(&app), "OC | fix the bug");
    app.config.tabbar.max_label_chars = 5;
    assert_eq!(label(&app), "OC |\u{2026}");
    app.config.tabbar.max_label_chars = 32;
    app.config.tabbar.live_title = false;
    assert_eq!(label(&app), "1");
    app.config.tabbar.live_title = true;
    // An empty title (opencode resets it on exit) is no title.
    app.tabs[0].terminal.feed(b"\x1b]2;\x07");
    assert_eq!(label(&app), "1");
    // Back at the prompt, a leftover title never resurfaces.
    app.tabs[0].terminal.feed(b"\x1b]2;stale\x07");
    app.tabs[0].running = false;
    app.tabs[0].foreground.title_baseline = app.tabs[0].terminal.title_version();
    assert_eq!(label(&app), "1");
    app.tabs[0].running = true;
    assert_eq!(label(&app), "1");
}

#[test]
fn attention_glows_only_unseen_tabs_and_viewing_clears_it() {
    let (mut app, _inputs) = app_with_tabs(3);
    let now = Instant::now();
    app.active = 0;
    app.focused = true;
    // The watched tab never glows; its results are read on the spot.
    app.tabs[0].terminal.feed(b"\x1b]7501;state=done\x1b\\");
    assert!(app.tabs[0].terminal.take_attention());
    app.tab_wants_attention(0, now);
    assert!(app.tabs[0].attention.is_none());
    assert_eq!(app.tabs[0].terminal.status().len(), 0);
    // Another strip tab is unseen.
    app.tabs[1].terminal.feed(b"\x1b]7501;state=error\x1b\\");
    assert!(app.tab_wants_attention(1, now));
    assert_eq!(app.tabs[1].attention, Some(now));
    // A burst does not restart the pulse until the repulse delay.
    assert!(!app.tab_wants_attention(1, now + Duration::from_secs(1)));
    assert_eq!(app.tabs[1].attention, Some(now));
    let later = now + crate::tabbar::GLOW_REPULSE;
    assert!(app.tab_wants_attention(1, later));
    assert_eq!(app.tabs[1].attention, Some(later));
    // With the window in the background even the displayed tab glows,
    // until focus returns.
    app.focused = false;
    assert!(app.tab_wants_attention(0, now));
    app.on_focused(true);
    assert!(app.tabs[0].attention.is_none());
    // Activating tab 1 clears its glow and reads its error result.
    app.switch_tab(1);
    assert!(app.tabs[1].attention.is_none());
    assert_eq!(app.tabs[1].terminal.status().len(), 0);
    // `off` never glows.
    app.config.tabbar.attention = "off".into();
    assert!(!app.tab_wants_attention(2, now));
    assert!(app.tabs[2].attention.is_none());
}

#[test]
fn peeking_and_unparking_clear_a_parked_tab_glow() {
    let (mut app, _inputs) = app_with_tabs(3);
    app.focused = true;
    app.park_tab(app.tabs[2].id);
    let parked = app.tabs.iter().position(|t| t.background).unwrap();
    let id = app.tabs[parked].id;
    assert!(app.tab_wants_attention(parked, Instant::now()));
    assert!(app.background_labels()[0].glow.is_some());
    app.peek_background_tab(id);
    let index = app.tab_index(id).unwrap();
    assert!(app.tabs[index].attention.is_none());
    app.switch_tab(0);
    assert!(app.tab_wants_attention(index, Instant::now()));
    app.unpark_tab(id);
    let index = app.tab_index(id).unwrap();
    assert!(app.tabs[index].attention.is_none());
}

#[test]
fn direct_tab_jump_targets_only_foreground_tabs_and_exits_peek() {
    let (mut app, _) = app_with_tabs(3);
    app.park_tab(2); // foreground: [0, 1], parked: [2]
    assert_eq!(app.foreground_count(), 2);

    // Index 2 is the parked tab: `Cmd+3` must be a no-op, not a peek.
    app.switch_foreground_tab(2);
    assert!(!app.is_peeking());
    assert_eq!(app.tabs[app.active].id, 0);

    // Peeking the parked tab, then hitting a foreground slot exits the peek.
    app.peek_background_tab(2);
    assert!(app.is_peeking());
    app.switch_foreground_tab(2);
    assert!(app.is_peeking(), "out-of-foreground index stays ignored");
    app.switch_foreground_tab(1);
    assert!(!app.is_peeking());
    assert_eq!(app.tabs[app.active].id, 1);
}

#[test]
fn parking_active_tab_marks_revealed_neighbour_seen_and_syncs_title() {
    let (mut app, _) = app_with_tabs(2);
    app.focused = true;
    app.tabs[0].terminal.feed(b"\x1b]2;neighbour\x07");
    app.tabs[1].terminal.feed(b"\x1b]2;parked-me\x07");
    app.switch_tab(1);
    assert!(app.tab_wants_attention(0, Instant::now()));
    app.tabs[0]
        .terminal
        .feed(b"\x1b]7501;state=done:id=job\x1b\\");
    assert!(app.tabs[0].attention.is_some());
    assert_eq!(app.tabs[0].terminal.status().len(), 1);

    app.park_tab(1);
    assert_eq!(app.tabs[app.active].id, 0);
    assert!(app.tabs[0].attention.is_none());
    assert_eq!(app.tabs[0].terminal.status().len(), 0);
    assert_eq!(app.window_title, "neighbour");
}

#[test]
fn osc7_liveness_follows_terminal_ownership() {
    // Reported after the shell last owned the terminal: live.
    assert!(osc7_is_live(2, 1, false));
    // Leftover from a finished job (`ssh`, file manager): stale.
    assert!(!osc7_is_live(1, 1, false));
    assert!(!osc7_is_live(0, 0, false));
    // At the prompt the shell's own report is always current.
    assert!(osc7_is_live(1, 1, true));
}

#[test]
fn title_falls_back_to_tab_number() {
    // Templates that render to nothing fall back: `$title` alone on a
    // shell that never sets one, or a blank template.
    let cfg = TabbarConfig {
        title_format: "$title".to_string(),
        ..TabbarConfig::default()
    };
    assert_eq!(format_title(&vars("", None, None, 0), &cfg), "Tab 1");
    assert_eq!(format_title(&vars("", None, None, 2), &cfg), "Tab 3");
}

#[test]
fn osc_title_is_opt_in() {
    // The default template doesn't mention `$title`, so it's ignored.
    let cfg = cfg();
    assert_eq!(
        format_title(&vars("nvim | ~/dev", Some("nvim"), Some("~/dev"), 0), &cfg),
        "nvim | ~/dev"
    );
    // ...but it can be composed explicitly.
    let cfg = TabbarConfig {
        title_format: "$title | $command | $cwd".to_string(),
        ..TabbarConfig::default()
    };
    assert_eq!(
        format_title(&vars("nvim | ~/dev", Some("nvim"), Some("~/dev"), 0), &cfg),
        "nvim | ~/dev | nvim | ~/dev"
    );
}

#[test]
fn literal_text_is_preserved() {
    let brackets = TabbarConfig {
        title_format: "$command [$cwd] ($tab)".to_string(),
        ..TabbarConfig::default()
    };
    assert_eq!(
        format_title(&vars("", Some("zsh"), Some("~/dev"), 1), &brackets),
        "zsh [~/dev] (2)"
    );
    // A template without variables is its own label, verbatim.
    let literal = TabbarConfig {
        title_format: "my terminal".to_string(),
        ..TabbarConfig::default()
    };
    assert_eq!(
        format_title(&vars("", None, None, 0), &literal),
        "my terminal"
    );
}

#[test]
fn all_empty_variables_fall_back_to_tab_number() {
    // Nothing resolved yet (fresh tab, unsupported platform): the
    // stock `$command | $cwd` shows the tab number rather than a bare
    // separator, and surrounding literals don't keep an empty label.
    let stock = cfg();
    assert_eq!(format_title(&vars("", None, None, 0), &stock), "Tab 1");
    assert_eq!(format_title(&vars("", None, None, 2), &stock), "Tab 3");
    let wrapped = TabbarConfig {
        title_format: "a[$command]b".to_string(),
        ..TabbarConfig::default()
    };
    assert_eq!(format_title(&vars("", None, None, 0), &wrapped), "Tab 1");
    // Any one non-empty variable is enough to render the template.
    assert_eq!(
        format_title(&vars("", None, Some("~/dev"), 0), &stock),
        "| ~/dev"
    );
}

#[test]
fn braced_variables_delimit_names() {
    let cfg = TabbarConfig {
        title_format: "${command}s ${tab}!".to_string(),
        ..TabbarConfig::default()
    };
    assert_eq!(
        format_title(&vars("", Some("zsh"), None, 1), &cfg),
        "zshs 2!"
    );
    // Unterminated brace stays literal.
    let cfg = TabbarConfig {
        title_format: "${command".to_string(),
        ..TabbarConfig::default()
    };
    assert_eq!(
        format_title(&vars("", Some("zsh"), None, 0), &cfg),
        "${command"
    );
}

#[test]
fn dollar_literals_and_unknown_names_stay_visible() {
    let cfg = TabbarConfig {
        title_format: "$$5 $5 $nope $ $cwd".to_string(),
        ..TabbarConfig::default()
    };
    assert_eq!(
        format_title(&vars("", None, Some("/tmp"), 0), &cfg),
        "$5 $5 $nope $ /tmp"
    );
}

#[test]
fn values_are_not_rescanned() {
    let cfg = TabbarConfig {
        title_format: "[$cwd]".to_string(),
        ..TabbarConfig::default()
    };
    assert_eq!(
        format_title(&vars("", None, Some("/tmp/$weird/$cwd"), 0), &cfg),
        "[/tmp/$weird/$cwd]"
    );
}

#[test]
fn blank_template_falls_back_to_tab_number() {
    for template in ["", "   ", "$command", "$command $cwd"] {
        let cfg = TabbarConfig {
            title_format: template.to_string(),
            ..TabbarConfig::default()
        };
        assert_eq!(
            format_title(&vars("", None, None, 1), &cfg),
            "Tab 2",
            "template {template:?}"
        );
    }
}

#[test]
fn long_composed_label_truncates_with_ellipsis() {
    let cfg = cfg();
    let long = "a".repeat(100);
    let label = format_title(&vars("", Some(&long), None, 0), &cfg);
    assert_eq!(label.chars().count(), cfg.max_label_chars);
    assert!(label.ends_with('…'));
    // Truncation happens after interpolation, at the final char count.
    let cfg = TabbarConfig {
        max_label_chars: 3,
        title_format: "x $tab y".to_string(),
        ..TabbarConfig::default()
    };
    assert_eq!(format_title(&vars("", None, None, 0), &cfg), "x …");
}

#[test]
fn bar_visibility_follows_platform() {
    let cfg = cfg();
    if cfg!(target_os = "macos") {
        // Merged titlebar: always reserved so content never slides
        // under the traffic lights.
        assert_eq!(bar_height_points(0, &cfg), cfg.height);
        assert_eq!(bar_height_points(1, &cfg), cfg.height);
        assert_eq!(bar_height_points(2, &cfg), cfg.height);
    } else {
        assert_eq!(bar_height_points(0, &cfg), 0.0);
        assert_eq!(bar_height_points(1, &cfg), 0.0);
        assert_eq!(bar_height_points(2, &cfg), cfg.height);
    }
    if cfg!(target_os = "macos") {
        assert_eq!(tab_bar_px(2.0, 1, &cfg), cfg.height * 2.0);
    } else {
        assert_eq!(tab_bar_px(2.0, 1, &cfg), 0.0);
    }
    assert_eq!(tab_bar_px(2.0, 2, &cfg), cfg.height * 2.0);
}

#[test]
fn tab_bar_px_follows_scale() {
    let cfg = cfg();
    assert_eq!(tab_bar_px(1.0, 2, &cfg), cfg.height);
    assert_eq!(tab_bar_px(2.0, 2, &cfg), cfg.height * 2.0);
    assert_eq!(tab_bar_px(0.0, 2, &cfg), cfg.height);
    assert_eq!(tab_bar_px(f32::NAN, 2, &cfg), cfg.height);
}

#[test]
fn term_height_subtracts_tab_bar() {
    let cfg = cfg();
    assert_eq!(term_height_px(600, 1.0, 2, &cfg), 600 - cfg.height as u32);
    if cfg!(target_os = "macos") {
        // Merged titlebar: the single-tab bar still takes space.
        assert_eq!(term_height_px(600, 1.0, 1, &cfg), 600 - cfg.height as u32);
    } else {
        assert_eq!(term_height_px(600, 1.0, 1, &cfg), 600);
    }
    assert_eq!(term_height_px(10, 1.0, 2, &cfg), 1);
    assert_eq!(term_height_px(0, 1.0, 2, &cfg), 1);
}

#[test]
fn window_title_falls_back_to_app_name() {
    let config = Config::default();
    assert_eq!(window_title_for("", &config), "cometty");
    assert_eq!(window_title_for("nvim | ~/dev", &config), "nvim | ~/dev");
}

#[test]
fn active_index_ignores_removals_after_it() {
    assert_eq!(active_after_removals(0, &[2], 2), 0);
    assert_eq!(active_after_removals(1, &[2], 2), 1);
}

#[test]
fn active_index_shifts_down_past_removed_tabs() {
    // Tab 0 exits while tab 1 is active: old tab 1 slides to 0.
    assert_eq!(active_after_removals(1, &[0], 2), 0);
    assert_eq!(active_after_removals(2, &[0], 2), 1);
    assert_eq!(active_after_removals(2, &[0, 1], 1), 0);
}

#[test]
fn active_index_lands_on_next_tab_when_it_is_removed() {
    // Active tab itself exits: focus the tab sliding into its slot.
    assert_eq!(active_after_removals(1, &[1], 2), 1);
    // ...or the new last tab when the old last tab went away.
    assert_eq!(active_after_removals(2, &[2], 2), 1);
    assert_eq!(active_after_removals(0, &[0], 1), 0);
}

#[test]
fn active_index_empty_tabs_stays_zero() {
    assert_eq!(active_after_removals(0, &[0], 0), 0);
}

#[test]
fn cycle_wraps_around_both_directions() {
    assert_eq!(next_tab_index(0, 3, 1), 1);
    assert_eq!(next_tab_index(2, 3, 1), 0);
    assert_eq!(next_tab_index(0, 3, -1), 2);
    assert_eq!(next_tab_index(1, 3, -1), 0);
    // Single tab (or none) stays put.
    assert_eq!(next_tab_index(0, 1, 1), 0);
    assert_eq!(next_tab_index(0, 1, -1), 0);
    assert_eq!(next_tab_index(0, 0, 1), 0);
}

#[test]
fn history_eviction_rebases_or_cancels_selections() {
    let (pty, _, _) = crate::pty::test_support::session();
    let mut tab = Tab::new(0, Terminal::new(4, 2, crate::theme::Theme::default()), pty);
    tab.selection = Some(Selection {
        anchor: CellPos { x: 0, y: 3 },
        active: CellPos { x: 2, y: 3 },
    });
    tab.select_anchor = Some(CellPos { x: 0, y: 3 });
    tab.selecting = true;
    tab.rebase_selection(1);
    let selection = tab.selection.unwrap();
    assert_eq!((selection.anchor.y, selection.active.y), (2, 2));
    assert_eq!(tab.select_anchor.unwrap().y, 2);
    // The anchor row itself was evicted: don't silently select whatever
    // recycled storage now occupies that line.
    tab.rebase_selection(3);
    assert!(tab.selection.is_none());
    assert!(tab.select_anchor.is_none());
    assert!(!tab.selecting);
}

#[test]
fn apply_settings_theme_change_updates_all_open_tabs_including_background() {
    use crate::theme::{Rgb, Theme};

    let (mut app, _inputs) = app_with_tabs(3);
    app.tabs[2].background = true;
    for tab in &mut app.tabs {
        tab.terminal.feed(b"\r\nD\x1b[31mR\x1b[38;2;1;2;3mT\x1b[0m");
    }
    let content_versions: Vec<_> = app
        .tabs
        .iter()
        .map(|tab| tab.terminal.grid().content_version)
        .collect();
    let versions: Vec<_> = app
        .tabs
        .iter()
        .map(|tab| tab.terminal.grid().version)
        .collect();

    let old = app.config.clone();
    app.config.theme.name = "vscode".to_string();
    app.apply_settings_changes(&old);

    let vscode = Theme::vscode();
    assert_eq!(app.theme, vscode);
    for (i, tab) in app.tabs.iter().enumerate() {
        let grid = tab.terminal.grid();
        assert_eq!(tab.terminal.theme(), vscode, "tab {i}");
        assert_ne!(grid.version, versions[i], "tab {i} view version bumped");
        assert_eq!(
            grid.content_version, content_versions[i],
            "tab {i} content version kept"
        );
        let y = grid.cursor().y;
        assert_eq!(
            grid.cell(0, y).unwrap().effective_fg(&vscode),
            vscode.foreground
        );
        assert_eq!(
            grid.cell(0, y).unwrap().effective_bg(&vscode),
            vscode.background
        );
        assert_eq!(
            grid.cell(1, y).unwrap().effective_fg(&vscode),
            vscode.ansi(1)
        );
        assert_eq!(
            grid.cell(2, y).unwrap().effective_fg(&vscode),
            Rgb::new(1, 2, 3)
        );
        assert_eq!(
            grid.cell(10, y).unwrap().effective_bg(&vscode),
            vscode.background
        );
    }

    // Toggling `bold_is_bright` updates every tab live (bumping view version
    // only) and is preserved across subsequent theme switches.
    let versions_before_bold: Vec<_> = app
        .tabs
        .iter()
        .map(|tab| tab.terminal.grid().version)
        .collect();
    let old = app.config.clone();
    app.config.theme.bold_is_bright = false;
    app.apply_settings_changes(&old);
    let vscode_no_bright = vscode.with_bold_is_bright(false);
    assert_eq!(app.theme, vscode_no_bright);
    for (i, tab) in app.tabs.iter().enumerate() {
        let grid = tab.terminal.grid();
        assert_eq!(tab.terminal.theme(), vscode_no_bright, "tab {i}");
        assert_ne!(
            grid.version, versions_before_bold[i],
            "tab {i} view version bumped"
        );
        assert_eq!(
            grid.content_version, content_versions[i],
            "tab {i} content version kept"
        );
    }

    // Switching theme name keeps `bold_is_bright = false`.
    let old = app.config.clone();
    app.config.theme.name = "iterm".to_string();
    app.apply_settings_changes(&old);
    let iterm_no_bright = Theme::iterm().with_bold_is_bright(false);
    assert_eq!(app.theme, iterm_no_bright);
    assert!(
        app.tabs
            .iter()
            .all(|tab| tab.terminal.theme() == iterm_no_bright)
    );

    // CLI --theme override keeps owning the live color palette, while
    // `bold_is_bright` still applies live.
    app.settings.cli_theme_override = Some("iterm".to_string());
    let old = app.config.clone();
    app.config.theme.name = "tomorrow-night".to_string();
    app.apply_settings_changes(&old);
    assert_eq!(app.theme, iterm_no_bright);
    assert!(
        app.tabs
            .iter()
            .all(|tab| tab.terminal.theme() == iterm_no_bright)
    );

    let old = app.config.clone();
    app.config.theme.bold_is_bright = true;
    app.apply_settings_changes(&old);
    let iterm_bright = Theme::iterm().with_bold_is_bright(true);
    assert_eq!(app.theme, iterm_bright);
    assert!(
        app.tabs
            .iter()
            .all(|tab| tab.terminal.theme() == iterm_bright)
    );
}

#[test]
fn move_tab_by_reorders_within_foreground_bounds_only() {
    let (mut app, _) = app_with_tabs(4);
    app.park_tab(3); // foreground: [0, 1, 2], parked: [3]
    app.active = 1;
    // Boundary and non-foreground moves are no-ops.
    assert!(!app.move_tab_by(0, -1));
    assert!(!app.move_tab_by(2, 1));
    assert!(!app.move_tab_by(3, -1));
    assert!(!app.move_tab_by(99, 1));
    assert_eq!(
        app.tabs.iter().map(|t| t.id).collect::<Vec<_>>(),
        [0, 1, 2, 3]
    );
    // Move middle tab right, then left.
    assert!(app.move_tab_by(1, 1));
    assert_eq!(
        app.tabs.iter().map(|t| t.id).collect::<Vec<_>>(),
        [0, 2, 1, 3]
    );
    assert_eq!(app.tabs[app.active].id, 1);
    assert!(app.move_tab_by(1, -1));
    assert_eq!(
        app.tabs.iter().map(|t| t.id).collect::<Vec<_>>(),
        [0, 1, 2, 3]
    );
    assert_eq!(app.tabs[app.active].id, 1);
}

#[test]
fn close_other_tabs_preserves_parked_tabs_and_focuses_target_when_active_closes() {
    let (mut app, _) = app_with_tabs(5);
    app.park_tab(4); // fg: [0, 1, 2, 3], bg: [4]
    app.active = 0;
    assert!(app.close_other_tabs(2));
    assert_eq!(app.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [2, 4]);
    assert_eq!(app.foreground_count(), 1);
    assert_eq!(app.background_count(), 1);
    assert_eq!(app.tabs[app.active].id, 2);
    // No-op when only one foreground tab remains or target is parked.
    assert!(!app.close_other_tabs(2));
    assert!(!app.close_other_tabs(4));
    assert!(!app.close_other_tabs(99));

    // Closing other foreground tabs while peeking a parked tab keeps the peek.
    let (mut app, _) = app_with_tabs(4);
    app.park_tab(3); // fg: [0, 1, 2], bg: [3]
    app.peek_background_tab(3);
    assert!(app.close_other_tabs(1));
    assert_eq!(app.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 3]);
    assert!(app.is_peeking());
    assert_eq!(app.tabs[app.active].id, 3);
}

#[test]
fn close_tabs_to_right_preserves_left_and_parked_tabs() {
    let (mut app, _) = app_with_tabs(5);
    app.park_tab(4); // fg: [0, 1, 2, 3], bg: [4]
    app.active = 3;
    // Rightmost foreground tab and parked tabs are no-ops.
    assert!(!app.close_tabs_to_right(3));
    assert!(!app.close_tabs_to_right(4));
    assert!(!app.close_tabs_to_right(99));
    // Active tab (3) was closed: focus lands on the acted-on tab (1).
    assert!(app.close_tabs_to_right(1));
    assert_eq!(app.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [0, 1, 4]);
    assert_eq!(app.foreground_count(), 2);
    assert_eq!(app.background_count(), 1);
    assert_eq!(app.tabs[app.active].id, 1);

    // Surviving active tab to the left stays active.
    let (mut app, _) = app_with_tabs(4);
    app.active = 0;
    assert!(app.close_tabs_to_right(1));
    assert_eq!(app.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [0, 1]);
    assert_eq!(app.tabs[app.active].id, 0);
}

#[test]
fn current_cwd_and_duplicate_cwd_handle_osc7_local_remote_and_vanished_dirs() {
    let (mut app, _) = app_with_tabs(2);
    app.local_host = Some("myhost".into());
    let existing = std::env::temp_dir();
    let existing_str = existing.to_str().unwrap().to_string();
    assert_eq!(app.tabs[0].current_cwd(), None);
    assert_eq!(app.duplicate_cwd_for(0), None);

    // Fallback to spawn_cwd before first kernel query.
    app.tabs[0].spawn_cwd = Some(existing_str.clone());
    assert_eq!(app.tabs[0].current_cwd(), Some(existing_str.as_str()));
    assert_eq!(
        app.duplicate_cwd_for(0).as_deref(),
        Some(existing_str.as_str())
    );

    // Remote OSC 7 is still copyable via current_cwd, while duplicate_cwd_for
    // falls back to the local shell directory.
    app.tabs[0]
        .terminal
        .feed(b"\x1b]7;file://remote.example/srv/app\x07");
    assert_eq!(app.tabs[0].current_cwd(), Some("/srv/app"));
    assert_eq!(
        app.duplicate_cwd_for(0).as_deref(),
        Some(existing_str.as_str())
    );

    // A vanished local directory is dropped for duplication.
    app.tabs[1].spawn_cwd = Some("/definitely-nonexistent-cometty-dir-xyz".into());
    assert_eq!(
        app.tabs[1].current_cwd(),
        Some("/definitely-nonexistent-cometty-dir-xyz")
    );
    assert_eq!(app.duplicate_cwd_for(1), None);
}

#[test]
fn context_menu_view_reflects_position_path_and_dismissal_invariants() {
    let (mut app, _) = app_with_tabs(3);
    app.active = 1;
    app.tabs[1].spawn_cwd = Some("/tmp".into());
    app.tab_menu = Some(crate::tabbar::TabContextMenu {
        tab_id: 1,
        pos: [220.0, 24.0],
    });
    let view = app.tab_context_menu_view().unwrap();
    assert_eq!(view.tab_id, 1);
    assert!(view.can_move_left);
    assert!(view.can_move_right);
    assert!(view.has_path);
    assert!(view.can_close_others);
    assert!(view.can_close_right);
    // No window geometry in headless tests, so no split has room.
    assert!(!view.can_split_right && !view.can_split_down);
    assert!(view.park_shortcut.is_some());

    // Inactive leftmost tab: cannot move left, no park shortcut hint, no path.
    app.tab_menu = Some(crate::tabbar::TabContextMenu {
        tab_id: 0,
        pos: [100.0, 20.0],
    });
    let view = app.tab_context_menu_view().unwrap();
    assert!(!view.can_move_left);
    assert!(view.can_move_right);
    assert!(!view.has_path);
    assert!(view.can_close_others);
    assert!(view.can_close_right);
    assert_eq!(view.park_shortcut, None);

    // Settings hides the menu view.
    app.settings.open = true;
    assert_eq!(app.tab_context_menu_view(), None);
    app.settings.open = false;

    // Parking or closing the target tab clears `tab_menu`.
    app.park_tab(0);
    assert_eq!(app.tab_menu, None);

    // Reconcile drops the menu when the bar height is zeroed.
    app.tab_menu = Some(crate::tabbar::TabContextMenu {
        tab_id: 1,
        pos: [100.0, 20.0],
    });
    app.config.tabbar.height = 0.0;
    app.reconcile_tab_menu();
    assert_eq!(app.tab_menu, None);
}

#[test]
fn handle_tab_context_action_clears_menu_and_dispatches_actions() {
    use crate::tabbar::{TabContextAction, TabContextMenu};
    let (mut app, _) = app_with_tabs(3);
    app.active = 0;
    app.tab_menu = Some(TabContextMenu {
        tab_id: 0,
        pos: [120.0, 20.0],
    });
    app.handle_tab_context_action(TabContextAction::MoveRight(0));
    assert_eq!(app.tab_menu, None);
    assert_eq!(app.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 0, 2]);

    app.tab_menu = Some(TabContextMenu {
        tab_id: 0,
        pos: [220.0, 20.0],
    });
    app.handle_tab_context_action(TabContextAction::CloseToRight(0));
    assert_eq!(app.tab_menu, None);
    assert_eq!(app.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 0]);

    app.tab_menu = Some(TabContextMenu {
        tab_id: 0,
        pos: [220.0, 20.0],
    });
    app.handle_tab_context_action(TabContextAction::Close(0));
    assert_eq!(app.tab_menu, None);
    assert_eq!(app.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [1]);
    // Split actions close the menu too; headless (no window geometry) the
    // split itself is refused without disturbing the tab.
    for action in [
        TabContextAction::SplitRight(1),
        TabContextAction::SplitDown(1),
    ] {
        app.tab_menu = Some(TabContextMenu {
            tab_id: 1,
            pos: [20.0, 20.0],
        });
        app.handle_tab_context_action(action);
        assert_eq!(app.tab_menu, None);
        assert_eq!(app.tabs[0].panes.len(), 1);
    }
}
