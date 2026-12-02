//! Session restoration glue: snapshot the open tabs into
//! [`crate::session`], respawn them at startup, and decide at exit whether
//! the next launch restores or starts fresh.
//!
//! Exit rule: tabs still open (Cmd+Q, window close button) are saved; no
//! tab left (every shell exited or was closed) removes the snapshot. The
//! final decision runs from `ApplicationHandler::exiting`, the only hook
//! macOS reaches on Cmd+Q (AppKit terminates the process right after it).
//! Scrollback is captured only there: debounced runtime snapshots stay
//! tabs-only crash insurance (and drop the previous quit's dumps).

use std::fs::File;
use std::path::PathBuf;
use std::time::Instant;

use crate::config::Config;
use crate::session::{self, PaneState, Session, TabState, WindowState};

use super::App;
use super::persistence::{SessionJob, SessionSaver};

/// Per-process session ownership. Inert (no path) unless this instance
/// holds the session lock, so tests and second instances never touch the
/// user's snapshot.
#[derive(Default)]
pub struct SessionState {
    path: Option<PathBuf>,
    _lock: Option<File>,
    /// Loaded at startup, consumed when the first window opens.
    restored: Option<Session>,
    /// Last windowed (non-fullscreen) geometry: a fullscreen quit restores
    /// the window it came from, not a screen-sized one.
    window: Option<WindowState>,
    saver: SessionSaver,
}

impl SessionState {
    /// Take the session lock and, when `[session] restore` asks for it,
    /// load the previous snapshot.
    pub fn open(config: &Config) -> Self {
        let Some(path) = session::default_path() else {
            return Self::default();
        };
        let Some(lock) = session::acquire_lock(&path) else {
            log::info!("another cometty instance owns the session; starting fresh");
            return Self::default();
        };
        let restored = if config.session.restores_tabs() {
            session::load(&path)
        } else {
            None
        };
        Self {
            path: Some(path),
            _lock: Some(lock),
            window: restored.as_ref().and_then(|s| s.window.clone()),
            restored,
            saver: SessionSaver::default(),
        }
    }

    /// The snapshot to restore in the first window, if any (once).
    pub fn take_restored(&mut self) -> Option<Session> {
        self.restored.take()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.saver.deadline()
    }

    /// Gives up the snapshot after the final save, so an instance relaunched
    /// by an update can take the lock and restore it. Nothing is written
    /// afterwards.
    pub fn release(&mut self) {
        self.path = None;
        self._lock = None;
    }
}

/// The split tree to install for a restored tab: `live` lists the saved
/// pane indices that actually spawned with their new IDs (in saved order).
/// With every pane alive the saved layout, focus, and zoom come back; if some
/// failed to spawn, the survivors share the tab in equal columns.
fn rebuild_tree(
    saved: &TabState,
    live: &[(usize, u64)],
    saved_panes: usize,
) -> crate::panes::PaneTree {
    let ids: Vec<u64> = live.iter().map(|&(_, id)| id).collect();
    let whole = live.len() == saved_panes;
    let mut tree = saved
        .shape()
        .filter(|_| whole)
        .and_then(|shape| crate::panes::PaneTree::from_shape(&shape, &ids))
        .unwrap_or_else(|| {
            let mut tree = crate::panes::PaneTree::new(ids[0]);
            for pair in ids.windows(2) {
                tree.split(pair[0], crate::panes::Axis::Columns, pair[1]);
            }
            tree.equalize();
            // Each split focuses its new pane; start on the first instead.
            tree.set_focus(ids[0]);
            tree
        });
    let leaf = |index: Option<usize>| {
        index.and_then(|i| {
            live.iter()
                .find(|&&(saved, _)| saved == i)
                .map(|&(_, id)| id)
        })
    };
    if let Some(id) = leaf(saved.focus) {
        tree.set_focus(id);
    }
    if let Some(id) = leaf(saved.zoom) {
        tree.set_focus(id);
        tree.toggle_zoom();
    }
    tree
}

impl App {
    /// Something a snapshot records changed (tabs, active tab, a shell's
    /// cwd, window geometry, the restore setting): schedule a debounced
    /// write so a crash still restores recent state.
    pub(crate) fn session_changed(&mut self) {
        if self.session.path.is_some() {
            self.session.saver.changed(Instant::now());
        }
    }

    /// Spawn the first window's tabs: the restored snapshot when there is
    /// one (tabs that fail to spawn are skipped), else a single default
    /// tab. Each restored tab replays its scrollback dump (when enabled)
    /// and the banner before the shell's first output is drained. Returns
    /// false when no tab could be spawned.
    pub(crate) fn spawn_initial_tabs(
        &mut self,
        cols: usize,
        rows: usize,
        restored: Option<Session>,
    ) -> bool {
        if let Some(restored) = restored {
            let replay = self.config.session.restores_scrollback();
            let session_path = self.session.path.clone();
            let mut ids = Vec::with_capacity(restored.tabs.len());
            for (saved_index, saved) in restored.tabs.iter().enumerate() {
                let panes = saved.pane_states();
                if !self.spawn_tab(cols, rows, panes[0].cwd.as_deref()) {
                    continue;
                }
                let id = self.tabs[self.active].id;
                self.tabs[self.active].background = saved.background;
                ids.push((saved_index, id));
                self.restore_pane_contents(0, &panes[0], &restored, replay, session_path.as_ref());
                if panes.len() > 1 {
                    self.restore_split_panes(
                        saved,
                        &panes,
                        cols,
                        rows,
                        &restored,
                        replay,
                        &session_path,
                    );
                }
            }
            if !self.tabs.is_empty() {
                log::info!("restored {} tabs", self.tabs.len());
                let active_id = ids
                    .iter()
                    .find(|(index, _)| *index == restored.active)
                    .map(|(_, id)| *id);
                // Foreground tabs are a prefix, so strip indices and
                // shortcuts stay index-aligned after restore.
                self.tabs.sort_by_key(|tab| tab.background);
                self.active = active_id.and_then(|id| self.tab_index(id)).unwrap_or(0);
                self.reconcile_removed_tabs(
                    Some(self.tabs[self.active].id),
                    self.is_peeking(),
                    self.active,
                );
                return true;
            }
            log::warn!("no restored tab could be spawned; opening a default tab");
        }
        self.spawn_tab(cols, rows, None)
    }

    /// Replay a restored pane's scrollback (when enabled) and feed it the
    /// restore banner, before its shell's first output is drained. `index`
    /// is the pane's position in the displayed tab's `panes`.
    fn restore_pane_contents(
        &mut self,
        index: usize,
        saved: &PaneState,
        restored: &Session,
        replay: bool,
        session_path: Option<&PathBuf>,
    ) {
        let dump = match (session_path, &saved.scrollback) {
            (Some(path), Some(name)) if replay => session::open_scrollback(path, name),
            _ => None,
        };
        let Some(pane) = self
            .tabs
            .get_mut(self.active)
            .and_then(|tab| tab.panes.get_mut(index))
        else {
            return;
        };
        let replayed = dump.is_some();
        if let Some(dump) = dump
            && let Err(e) = pane.terminal.replay(dump)
        {
            log::warn!("scrollback replay stopped early ({e})");
        }
        let banner = restored.banner(pane.terminal.cols(), replayed);
        pane.terminal.feed(banner.as_bytes());
    }

    /// Rebuild the displayed tab's split: spawn every pane after the first,
    /// install the saved tree (focus and zoom included), and size the panes.
    /// A pane whose shell fails to spawn is dropped and the survivors share
    /// the tab in equal columns.
    #[allow(clippy::too_many_arguments)] // One restore step; the pieces are independent.
    fn restore_split_panes(
        &mut self,
        saved: &TabState,
        panes: &[PaneState],
        cols: usize,
        rows: usize,
        restored: &Session,
        replay: bool,
        session_path: &Option<PathBuf>,
    ) {
        let first_id = self.tabs[self.active].id;
        // (saved index, pane ID) of every pane that exists now.
        let mut live: Vec<(usize, u64)> = vec![(0, first_id)];
        for (index, state) in panes.iter().enumerate().skip(1) {
            let id = self.next_tab_id;
            let Some(pane) = self.spawn_pane(id, cols, rows, state.cwd.clone()) else {
                continue;
            };
            self.next_tab_id = self.next_tab_id.wrapping_add(1);
            let tab = &mut self.tabs[self.active];
            tab.panes.push(pane);
            let position = tab.panes.len() - 1;
            live.push((index, id));
            self.restore_pane_contents(position, state, restored, replay, session_path.as_ref());
        }
        if live.len() < 2 {
            return;
        }
        self.tabs[self.active].tree = rebuild_tree(saved, &live, panes.len());
        self.sync_tab_sizes();
    }

    pub(crate) fn service_session_saves(&mut self, now: Instant) {
        if let Some(e) = self.session.saver.take_error() {
            log::warn!("failed to save session: {e}");
        }
        if self.session.saver.due(now, false) {
            self.submit_session_job(false);
        }
    }

    /// Final exit decision; joins the writer so the file is settled before
    /// the process ends.
    pub(crate) fn finish_session(&mut self) {
        self.submit_session_job(self.config.session.restores_scrollback());
        if let Some(e) = self.session.saver.finish() {
            log::warn!("failed to save session: {e}");
        }
    }

    fn submit_session_job(&mut self, scrollback: bool) {
        let Some(path) = self.session.path.clone() else {
            return;
        };
        let job = if !self.config.session.restores_tabs() {
            SessionJob::Remove
        } else if !self.tabs.is_empty() {
            let (snapshot, dumps) = self.session_snapshot(scrollback);
            SessionJob::Write(snapshot, dumps)
        } else if self.spawned_any {
            SessionJob::Remove
        } else {
            // Startup failed before any tab existed: keep the old snapshot.
            return;
        };
        self.session.saver.submit(path, job, || {});
    }

    /// The snapshot, plus each tab's VT dump when `scrollback` asks for it.
    /// Dumps are encoded here (the grids live on this thread); the worker
    /// only writes them.
    fn session_snapshot(&mut self, scrollback: bool) -> (Session, Vec<(String, Vec<u8>)>) {
        if let Some(w) = self.window.as_ref() {
            let size = w.inner_size();
            if !super::is_fullscreen_like(w, size.width, size.height) {
                let logical = size.to_logical::<f64>(w.scale_factor());
                self.session.window = Some(WindowState {
                    width: logical.width,
                    height: logical.height,
                    position: w.outer_position().ok().map(|p| (p.x, p.y)),
                });
            }
        }
        let mut dumps = Vec::new();
        let mut tabs = Vec::with_capacity(self.tabs.len());
        // One counter across every pane, so dump names stay unique per snapshot.
        let mut dump_index = 0;
        for t in &self.tabs {
            let order = t.tree.leaves();
            let mut panes = Vec::with_capacity(order.len());
            for id in &order {
                let Some(pane) = t.pane(*id) else {
                    continue;
                };
                let mut state = PaneState {
                    cwd: pane.shell_cwd().map(str::to_string),
                    scrollback: None,
                };
                let dump = if scrollback {
                    pane.terminal.dump_scrollback()
                } else {
                    Vec::new()
                };
                if dump.len() > session::MAX_SCROLLBACK_BYTES {
                    log::warn!(
                        "pane {} scrollback is {} bytes; not saved",
                        pane.id,
                        dump.len()
                    );
                } else if !dump.is_empty() {
                    let name = session::scrollback_name(dump_index);
                    dump_index += 1;
                    state.scrollback = Some(name.clone());
                    dumps.push((name, dump));
                }
                panes.push(state);
            }
            let mut state = TabState {
                background: t.background,
                ..TabState::default()
            };
            if panes.len() > 1 {
                state.panes = panes;
                state.set_layout(&t.tree, &order);
            } else if let Some(only) = panes.pop() {
                state.cwd = only.cwd;
                state.scrollback = only.scrollback;
            }
            tabs.push(state);
        }
        let active = if self.is_peeking() {
            self.focus_foreground_index()
        } else {
            self.active
        };
        let snapshot = Session::new(active, self.session.window.clone(), tabs);
        (snapshot, dumps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn app_at(path: &std::path::Path) -> App {
        let mut app = App::new(
            None,
            crate::theme::Theme::default(),
            Config::default(),
            crate::app::AppStartup {
                config_path_override: None,
                cli_theme: None,
                config_corrupt: false,
            },
            std::sync::Arc::new(std::sync::Mutex::new(crate::logbuf::LogBuffer::new(10))),
        );
        app.session.path = Some(path.to_path_buf());
        app
    }

    fn add_tab(app: &mut App, cwd: &str) {
        let (pty, _output, _input) = crate::pty::test_support::session();
        let terminal = crate::term::Terminal::new(20, 2, crate::theme::Theme::default());
        let mut tab = crate::app::Tab::new(app.next_tab_id, terminal, pty);
        tab.spawn_cwd = Some(cwd.to_string());
        app.next_tab_id += 1;
        app.tabs.push(tab);
        app.spawned_any = true;
    }

    #[test]
    fn a_committed_reorder_marks_and_snapshots_the_new_order_and_active_identity() {
        let path = std::env::temp_dir().join("cometty-session-reorder-not-written.toml");
        let mut app = app_at(&path);
        add_tab(&mut app, "/one");
        add_tab(&mut app, "/two");
        add_tab(&mut app, "/three");
        app.active = 1;
        assert!(app.session.deadline().is_none());
        assert!(app.reorder_tab(crate::tabbar::TabMove { id: 0, to: 2 }));
        assert!(app.session.deadline().is_some());
        let (snapshot, dumps) = app.session_snapshot(false);
        assert!(dumps.is_empty());
        assert_eq!(snapshot.active, 0);
        assert_eq!(
            snapshot
                .tabs
                .iter()
                .map(|tab| tab.cwd.as_deref())
                .collect::<Vec<_>>(),
            [Some("/two"), Some("/three"), Some("/one")]
        );
    }

    #[test]
    fn exit_saves_open_tabs_and_forgets_closed_sessions() {
        let dir = std::env::temp_dir().join(format!("cometty-app-session-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.toml");
        let cwd = dir.to_str().unwrap();

        // Quit with tabs open: saved in order, with the active tab.
        let mut app = app_at(&path);
        add_tab(&mut app, cwd);
        add_tab(&mut app, "/");
        app.active = 1;
        app.finish_session();
        let saved = session::load(&path).unwrap();
        assert_eq!(saved.active, 1);
        let cwds: Vec<_> = saved.tabs.iter().map(|t| t.cwd.as_deref()).collect();
        assert_eq!(cwds, [Some(cwd), Some("/")]);

        // Startup failure before any tab: the old snapshot survives.
        app_at(&path).finish_session();
        assert!(session::load(&path).is_some());

        // Every tab closed: next launch starts fresh.
        app.tabs.clear();
        app.finish_session();
        assert!(!path.exists());

        // Restore turned off: forgotten even with tabs open.
        let mut app = app_at(&path);
        add_tab(&mut app, cwd);
        app.finish_session();
        assert!(path.exists());
        app.config.session.restore = "off".to_string();
        app.finish_session();
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quit_saves_scrollback_only_when_enabled() {
        let dir = std::env::temp_dir().join(format!("cometty-app-sb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.toml");
        let cwd = dir.to_str().unwrap();

        let mut app = app_at(&path);
        add_tab(&mut app, cwd);
        add_tab(&mut app, cwd);
        let tab = &mut app.tabs[0].terminal;
        tab.feed(b"first\r\nsecond\r\nthird\r\n");
        let expected: Vec<_> = (0..3)
            .map(|i| tab.grid().global_line_cells(i).unwrap())
            .collect();

        // Debounced runtime snapshots never carry dumps.
        app.session_changed();
        app.service_session_saves(Instant::now() + Duration::from_secs(5));
        assert_eq!(app.session.saver.finish(), None);
        assert_eq!(session::load(&path).unwrap().tabs.len(), 2);
        assert!(!session::scrollback_dir(&path).exists());

        // Default quit: the written tab's dump replays its rows; the empty
        // tab references nothing.
        app.finish_session();
        let saved = session::load(&path).unwrap();
        assert_eq!(saved.tabs[1].scrollback, None);
        let name = saved.tabs[0]
            .scrollback
            .as_deref()
            .expect("dump referenced");
        let dump = session::open_scrollback(&path, name).unwrap();
        let mut replayed = crate::term::Terminal::new(20, 2, crate::theme::Theme::default());
        replayed.replay(dump).unwrap();
        let got: Vec<_> = (0..3)
            .map(|i| replayed.grid().global_line_cells(i).unwrap())
            .collect();
        assert_eq!(got, expected);

        // `tabs` keeps the tabs but no contents.
        app.config.session.restore = "tabs".to_string();
        app.finish_session();
        assert!(session::load(&path).unwrap().tabs[0].scrollback.is_none());
        assert!(!session::scrollback_dir(&path).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parked_tabs_keep_their_background_flag_in_the_snapshot() {
        let dir = std::env::temp_dir().join(format!("cometty-app-bg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.toml");
        let mut app = app_at(&path);
        add_tab(&mut app, "/");
        add_tab(&mut app, "/");
        add_tab(&mut app, "/");
        app.active = 1;
        app.park_tab(1);
        // A quit while peeking saves the foreground home, not the peek.
        app.toggle_peek_background();
        assert!(app.is_peeking());
        app.finish_session();
        let saved = session::load(&path).unwrap();
        assert_eq!(
            saved
                .tabs
                .iter()
                .map(|tab| tab.background)
                .collect::<Vec<_>>(),
            [false, false, true]
        );
        assert_eq!(saved.active, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn split_app(path: &std::path::Path) -> App {
        let mut app = app_at(path);
        add_tab(&mut app, "/solo");
        add_tab(&mut app, "/left");
        let id = app.next_tab_id;
        app.next_tab_id += 1;
        let (pty, _output, _input) = crate::pty::test_support::session();
        let mut pane = crate::app::tab::Pane::new(
            id,
            crate::term::Terminal::new(20, 2, crate::theme::Theme::default()),
            pty,
        );
        pane.spawn_cwd = Some("/right".into());
        let tab = &mut app.tabs[1];
        let mut tree = tab.tree.clone();
        assert!(tree.split(tab.id, crate::panes::Axis::Columns, id));
        tab.tree = tree;
        tab.panes.push(pane);
        app
    }

    #[test]
    fn a_split_tab_snapshots_every_pane_in_layout_order_with_focus() {
        let path = std::env::temp_dir().join("cometty-session-split-not-written.toml");
        let mut app = split_app(&path);
        app.tabs[1].tree.toggle_zoom();
        let (snapshot, dumps) = app.session_snapshot(false);
        assert!(dumps.is_empty());
        // The single-pane tab keeps the v1 shape; the split tab lists panes.
        assert_eq!(snapshot.tabs[0].cwd.as_deref(), Some("/solo"));
        assert!(snapshot.tabs[0].panes.is_empty());
        let split = &snapshot.tabs[1];
        assert_eq!(split.cwd, None);
        let cwds: Vec<_> = split.panes.iter().map(|p| p.cwd.as_deref()).collect();
        assert_eq!(cwds, [Some("/left"), Some("/right")]);
        assert_eq!(split.layout.len(), 3);
        assert_eq!((split.focus, split.zoom), (Some(1), Some(1)));
        assert!(split.shape().is_some());
    }

    #[test]
    fn a_split_tab_dumps_one_scrollback_per_pane_with_unique_names() {
        let dir = std::env::temp_dir().join(format!("cometty-split-sb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.toml");
        let cwd = dir.to_str().unwrap().to_string();
        let mut app = split_app(&path);
        for pane in &mut app.tabs[1].panes {
            pane.spawn_cwd = Some(cwd.clone());
        }
        let order = app.tabs[1].tree.leaves();
        app.tabs[1]
            .pane_mut(order[0])
            .unwrap()
            .terminal
            .feed(b"left side\r\n");
        app.tabs[1]
            .pane_mut(order[1])
            .unwrap()
            .terminal
            .feed(b"right side\r\n");
        app.finish_session();
        let saved = session::load(&path).unwrap();
        let panes = &saved.tabs[1].panes;
        assert_eq!(panes.len(), 2);
        let names: Vec<_> = panes.iter().filter_map(|p| p.scrollback.clone()).collect();
        assert_eq!(names.len(), 2);
        assert_ne!(names[0], names[1]);
        for (name, text) in names.iter().zip(["left side", "right side"]) {
            let dump = session::open_scrollback(&path, name).unwrap();
            let mut replayed = crate::term::Terminal::new(20, 2, crate::theme::Theme::default());
            replayed.replay(dump).unwrap();
            let row: String = replayed
                .grid()
                .global_line_cells(0)
                .unwrap()
                .iter()
                .map(|cell| cell.ch)
                .collect();
            assert!(row.starts_with(text), "{name}: {row:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn saved_split() -> TabState {
        let mut tree = crate::panes::PaneTree::new(0);
        tree.split(0, crate::panes::Axis::Columns, 1);
        tree.split(1, crate::panes::Axis::Rows, 2);
        tree.set_focus(2);
        tree.toggle_zoom();
        let mut state = TabState {
            panes: vec![PaneState::default(); 3],
            ..TabState::default()
        };
        state.set_layout(&tree, &[0, 1, 2]);
        state
    }

    #[test]
    fn restore_rebuilds_layout_focus_and_zoom_with_fresh_pane_ids() {
        let saved = saved_split();
        let tree = rebuild_tree(&saved, &[(0, 40), (1, 41), (2, 42)], 3);
        assert_eq!(tree.leaves(), vec![40, 41, 42]);
        assert_eq!(tree.focus(), 42);
        assert_eq!(tree.zoomed(), Some(42));
        assert_eq!(tree.shape().len(), 5);
    }

    #[test]
    fn restore_falls_back_to_equal_columns_when_a_shell_fails_to_spawn() {
        let saved = saved_split();
        // Saved pane 1 never spawned; panes 0 and 2 survive.
        let tree = rebuild_tree(&saved, &[(0, 40), (2, 42)], 3);
        assert_eq!(tree.leaves(), vec![40, 42]);
        assert_eq!(tree.focus(), 42);
        assert_eq!(tree.zoomed(), Some(42));
        let area = crate::panes::Rect::new(0, 0, 1001, 100);
        let layout = tree.layout_all(area, 1, crate::panes::MinSize { w: 8, h: 8 });
        let widths: Vec<u32> = layout.panes.iter().map(|(_, r)| r.w).collect();
        assert!(widths[0].abs_diff(widths[1]) <= 1, "{widths:?}");
    }

    #[test]
    fn restore_drops_focus_that_pointed_at_a_failed_pane() {
        let mut saved = saved_split();
        saved.focus = Some(1);
        saved.zoom = None;
        let tree = rebuild_tree(&saved, &[(0, 40), (2, 42)], 3);
        assert_eq!(tree.focus(), 40, "falls back to the first pane");
        assert_eq!(tree.zoomed(), None);
    }
}
