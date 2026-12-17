//! Per-tab and per-pane data model (`Tab`, `Pane`, title/link caches).

use std::time::{Duration, Instant};

use crate::procinfo;
use crate::pty::PtySession;
use crate::scrollbar::ScrollbarUi;
use crate::selection::Selection;
use crate::term::Terminal;

use super::super::panes::PaneGeometry;
use super::super::scheduling::{DrainSchedule, SyncPresentation};
use super::super::search::SearchPanel;
use super::label::{
    job_is_running, job_is_running_with_prompt, local_cwd_for, osc7_is_live, preferred_cwd,
};

/// Kernel facts for the `$command` / `$cwd` label variables, refreshed
/// only while the tab's PTY is producing output (see
/// [`Tab::refresh_title`]). `pgid`/`command` describe the foreground job;
/// `cwd` is the *shell's* directory, the fallback behind `OSC 7`, and
/// `cwd_baseline` tells a live OSC 7 report from a finished job's leftover.
/// Kept here so label rendering stays syscall-free.
#[derive(Default)]
pub(crate) struct Foreground {
    pub(super) pgid: Option<i32>,
    pub(super) command: Option<String>,
    pub(super) cwd: Option<String>,
    /// `Terminal::cwd_version` when the shell last owned the terminal;
    /// OSC 7 reports older than this are leftovers from a finished job.
    pub(super) cwd_baseline: u64,
    /// `Terminal::title_version` when the shell last owned the terminal;
    /// a newer title was set by the running job (see [`super::title_is_live`]).
    pub(super) title_baseline: u64,
}

/// Result of [`Tab::refresh_title`]: which cached facts moved.
#[derive(Default)]
pub(crate) struct TitleRefresh {
    /// The shell's working directory changed (session-snapshot input).
    pub cwd_changed: bool,
    /// Running/idle state changed (tray badge repaint input).
    pub chrome_changed: bool,
    /// A foreground job finished (a parked, unseen tab's attention input).
    pub job_ended: bool,
}

/// A foreground job found by [`Pane::live_foreground_job`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ForegroundJob {
    /// Executable basename to show in the close prompt, if any is known.
    pub command: Option<String>,
    /// `command` is the job's current executable (resolved live), not a
    /// stale cached name, so it may match `[window] confirm_close_exclude`.
    pub identified: bool,
}

impl ForegroundJob {
    fn live(name: String) -> Self {
        Self {
            command: Some(name),
            identified: true,
        }
    }

    fn display_only(command: Option<String>) -> Self {
        Self {
            command,
            identified: false,
        }
    }

    /// Whether `exclude` lists this job's verified executable name.
    pub(crate) fn is_excluded(&self, exclude: &[String]) -> bool {
        self.identified
            && self
                .command
                .as_deref()
                .is_some_and(|name| exclude.iter().any(|e| e == name))
    }
}

/// Cached view-space link runs for the hint underlines. Rebuilt only when
/// the grid view, link settings, tab working directory, or modifier-press
/// generation changed, so holding the hint modifier and moving the pointer
/// never re-scans the screen or re-probes the filesystem.
pub(crate) struct LinkHintCache {
    version: u64,
    detect_urls: bool,
    open_files: bool,
    detect_paths: bool,
    generation: u64,
    cwd: Option<String>,
    view: crate::links::HintView,
}

impl Default for LinkHintCache {
    fn default() -> Self {
        Self {
            version: u64::MAX,
            detect_urls: true,
            open_files: true,
            detect_paths: true,
            generation: u64::MAX,
            cwd: None,
            view: crate::links::HintView::default(),
        }
    }
}

/// One terminal pane: a terminal, its PTY, and all per-view state
/// (selection, scrollbar, find bar, link hints, sync, title facts).
///
/// A [`Tab`] owns one or more panes in a split tree. Pane IDs share the
/// tab-ID counter, so they are unique across the whole session, and a tab's
/// first pane takes the tab's ID.
pub struct Pane {
    /// Stable identity, unique across the session.
    pub(crate) id: u64,
    pub(crate) terminal: Terminal,
    pub(crate) pty: PtySession,
    /// A foreground job (not the shell prompt) owns the terminal, tracked
    /// by [`Tab::refresh_title`] from `OSC 133` prompt marks and the kernel.
    /// Never polled at idle.
    pub(crate) running: bool,
    /// Last observed `PromptTracker::finished_version`, so commands that start
    /// and finish inside one drain burst still trigger job-end handling.
    pub(crate) last_finished_version: u64,
    pub(crate) selection: Option<Selection>,
    pub(crate) selecting: bool,
    /// Granularity of the in-progress drag (char / word / line).
    pub(crate) select_mode: crate::selection::SelectMode,
    /// Raw press point (global) anchoring a word/line drag.
    pub(crate) select_anchor: Option<crate::selection::CellPos>,
    pub(crate) scrollbar: ScrollbarUi,
    pub(crate) is_alt: bool,
    pub(crate) foreground: Foreground,
    /// Per-pane find bar (query + matches + current).
    pub(crate) search: SearchPanel,
    /// Per-pane link hint cache (view only).
    pub(crate) link_hints: LinkHintCache,
    pub(crate) sync: SyncPresentation,
    pub(crate) visual_dirty: bool,
    /// Output arrived since the last [`Tab::refresh_title`] query.
    pub(crate) title_dirty: bool,
    pub(crate) last_key_write: Option<Instant>,
    pub(crate) last_output: Option<Instant>,
    pub(crate) last_service: Option<Instant>,
    pub(crate) input_notice: Option<String>,
    pub(crate) pending_reply: Option<Vec<u8>>,
    /// Directory the shell was spawned in when it overrode `[shell] cwd`
    /// (a restored pane): the snapshot fallback until the first kernel query.
    pub(crate) spawn_cwd: Option<String>,
    /// This pane wanted attention while it was unseen (bell, notification,
    /// OSC 7501 blocked/done/error); drives its border tint. The tab's own
    /// glow lives on [`Tab::attention`]. Cleared when the pane is seen.
    pub(crate) pane_attention: bool,
}

/// A tab: a split tree of [`Pane`]s plus tab-level state. It dereferences to
/// its *focused* pane, so code that acts on "the active terminal" keeps
/// working unchanged; code that must reach every pane iterates
/// [`Tab::panes`] explicitly.
pub struct Tab {
    /// Monotonic session identity; indices change on close and reorder.
    pub(crate) id: u64,
    /// Parked in the background tray: hidden from the main tab strip,
    /// reachable through the tray popover and in-place peek.
    pub(crate) background: bool,
    /// The foreground job finished while this tab was parked and unseen:
    /// the tray badge keeps an accent dot until the user peeks/unparks.
    pub(crate) bg_attention: bool,
    /// Something in this tab wanted attention while it was unseen (bell,
    /// notification, OSC 7501 blocked/done/error): the start of its glow
    /// pulse. Cleared when the user sees the tab; see `App::tab_seen`.
    pub(crate) attention: Option<Instant>,
    /// Pane arrangement, focus, and zoom. Always contains exactly the IDs
    /// in [`Self::panes`].
    pub(crate) tree: crate::panes::PaneTree,
    /// Never empty; order is creation order, not layout order.
    pub(crate) panes: Vec<Pane>,
    /// Which pane's output the drain serves next within this tab's turn
    /// (the focused pane alternates with a persistent round-robin cursor).
    pub(crate) pane_order: DrainSchedule,
    /// Pane that pointer events act on while a handler runs, when it differs
    /// from the focused pane (the wheel scrolls the pane under the pointer
    /// without stealing focus). `Deref` follows it; always cleared again by
    /// [`crate::app::App::with_pointer_target`].
    pub(crate) input_target: Option<u64>,
}

impl std::ops::Deref for Tab {
    type Target = Pane;

    fn deref(&self) -> &Pane {
        &self.panes[self.target_index()]
    }
}

impl std::ops::DerefMut for Tab {
    fn deref_mut(&mut self) -> &mut Pane {
        let index = self.target_index();
        &mut self.panes[index]
    }
}

impl Tab {
    pub(crate) fn new(id: u64, terminal: Terminal, pty: PtySession) -> Self {
        Self {
            id,
            background: false,
            bg_attention: false,
            attention: None,
            tree: crate::panes::PaneTree::new(id),
            panes: vec![Pane::new(id, terminal, pty)],
            pane_order: DrainSchedule::default(),
            input_target: None,
        }
    }

    /// A foreground job runs in any pane (the tab's tray/strip "running" state).
    pub(crate) fn any_running(&self) -> bool {
        self.panes.iter().any(|pane| pane.running)
    }

    /// OSC 7501 record counts across every pane, for the tab badge.
    pub(crate) fn status_summary(&self) -> crate::progstatus::StatusSummary {
        let mut total = crate::progstatus::StatusSummary::default();
        for pane in &self.panes {
            total.merge(pane.terminal.status().summary());
        }
        total
    }

    /// Focus moved to pane `id`: whatever it flagged is now read.
    pub(crate) fn pane_focused(&mut self, id: u64) {
        if let Some(pane) = self.pane_mut(id) {
            pane.pane_attention = false;
            pane.terminal.acknowledge_status();
        }
    }

    /// Index of the pane `Deref` resolves to: the pointer target while a
    /// handler set one, else the focused pane.
    fn target_index(&self) -> usize {
        let id = self.input_target.unwrap_or_else(|| self.tree.focus());
        self.panes
            .iter()
            .position(|pane| pane.id == id)
            .unwrap_or_else(|| self.focus_index())
    }

    /// Index of the focused pane in [`Self::panes`].
    pub(crate) fn focus_index(&self) -> usize {
        let focus = self.tree.focus();
        self.panes
            .iter()
            .position(|pane| pane.id == focus)
            .unwrap_or(0)
    }

    /// Remove pane `id`, its sibling taking the space. Returns `false` (and
    /// changes nothing) when it is the tab's only pane or does not exist; the
    /// caller closes the whole tab in the first case.
    pub(crate) fn remove_pane(&mut self, id: u64) -> bool {
        if self.tree.close(id) != crate::panes::Closed::Removed {
            return false;
        }
        if let Some(index) = self.panes.iter().position(|pane| pane.id == id) {
            self.panes.remove(index);
            self.pane_order.removed(&[index], self.panes.len());
        }
        true
    }

    /// The focused pane.
    #[cfg(test)]
    pub(crate) fn focused(&self) -> &Pane {
        &self.panes[self.focus_index()]
    }

    pub(crate) fn focused_mut(&mut self) -> &mut Pane {
        let index = self.focus_index();
        &mut self.panes[index]
    }

    /// Resize every visible pane's terminal and PTY to its layout rectangle.
    /// Hidden (zoomed-away) panes keep their last size, so toggling zoom
    /// does not signal their children. Returns whether any pane resized.
    pub(crate) fn apply_layout(&mut self, geo: &PaneGeometry<'_>) -> bool {
        let layout = geo.layout(self);
        let mut changed = false;
        for (id, rect) in layout.panes {
            let (cols, rows) = geo.grid_for(rect);
            if let Some(pane) = self.pane_mut(id) {
                changed |= pane.resize(cols, rows);
            }
        }
        changed
    }

    pub(crate) fn pane(&self, id: u64) -> Option<&Pane> {
        self.panes.iter().find(|pane| pane.id == id)
    }

    pub(crate) fn pane_mut(&mut self, id: u64) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|pane| pane.id == id)
    }

    /// Re-query the kernel facts behind `$command` / `$cwd` for every pane
    /// whose PTY produced output since the last query. A finished job in an
    /// unseen parked tab raises the tray attention dot.
    pub(crate) fn refresh_title(&mut self, displayed: bool) -> TitleRefresh {
        let mut total = TitleRefresh::default();
        for pane in &mut self.panes {
            if !std::mem::take(&mut pane.title_dirty) {
                continue;
            }
            let refresh = pane.refresh_title();
            total.cwd_changed |= refresh.cwd_changed;
            total.chrome_changed |= refresh.chrome_changed;
            if refresh.job_ended && self.background && !displayed && !self.bg_attention {
                self.bg_attention = true;
                total.chrome_changed = true;
            }
        }
        total
    }
}

impl Pane {
    /// Resize this pane's terminal and PTY when the grid dimensions changed,
    /// clearing any active selection whose coordinates no longer match.
    pub(crate) fn resize(&mut self, cols: usize, rows: usize) -> bool {
        if cols == self.terminal.cols() && rows == self.terminal.rows() {
            return false;
        }
        self.terminal.resize(cols, rows);
        self.pty.resize(cols, rows);
        self.selection = None;
        self.selecting = false;
        self.select_mode = crate::selection::SelectMode::Char;
        self.select_anchor = None;
        true
    }

    /// Drop the selection and any in-progress drag.
    pub(crate) fn clear_selection(&mut self) {
        self.selection = None;
        self.selecting = false;
        self.select_mode = crate::selection::SelectMode::Char;
        self.select_anchor = None;
    }

    /// Global indices move when history is evicted. Keep a drag on the same
    /// surviving rows; if either endpoint disappeared, cancel rather than
    /// selecting unrelated recycled storage.
    pub(crate) fn rebase_selection(&mut self, dropped: usize) {
        if dropped == 0 {
            return;
        }
        let valid = self.selection.as_mut().is_none_or(|selection| {
            if let (Some(anchor), Some(active)) = (
                selection.anchor.y.checked_sub(dropped),
                selection.active.y.checked_sub(dropped),
            ) {
                selection.anchor.y = anchor;
                selection.active.y = active;
                true
            } else {
                false
            }
        });
        let anchor_valid = self.select_anchor.as_mut().is_none_or(|anchor| {
            if let Some(y) = anchor.y.checked_sub(dropped) {
                anchor.y = y;
                true
            } else {
                false
            }
        });
        if !valid || !anchor_valid {
            self.selection = None;
            self.select_anchor = None;
            self.selecting = false;
            self.select_mode = crate::selection::SelectMode::Char;
        }
    }

    pub(crate) fn new(id: u64, terminal: Terminal, pty: PtySession) -> Self {
        Self {
            id,
            terminal,
            pty,
            running: false,
            last_finished_version: 0,
            selection: None,
            selecting: false,
            select_mode: crate::selection::SelectMode::Char,
            select_anchor: None,
            scrollbar: ScrollbarUi::new(Instant::now()),
            is_alt: false,
            foreground: Foreground::default(),
            search: SearchPanel::default(),
            link_hints: LinkHintCache::default(),
            sync: SyncPresentation::default(),
            visual_dirty: true,
            title_dirty: false,
            last_key_write: None,
            last_output: None,
            last_service: None,
            input_notice: None,
            pending_reply: None,
            spawn_cwd: None,
            pane_attention: false,
        }
    }

    /// View-space link runs, rebuilt when the grid view, link settings,
    /// working directory, or modifier-press generation changed.
    pub(crate) fn link_hints(
        &mut self,
        config: &crate::config::LinksConfig,
        generation: u64,
        home: Option<&str>,
        local_host: Option<&str>,
    ) -> &crate::links::HintView {
        let version = self.terminal.grid().version;
        let cwd = self.local_cwd(local_host);
        if self.link_hints.version != version
            || self.link_hints.detect_urls != config.detect_urls
            || self.link_hints.open_files != config.open_files
            || self.link_hints.detect_paths != config.detect_paths
            || self.link_hints.generation != generation
            || self.link_hints.cwd.as_deref() != cwd
        {
            let cwd_owned = cwd.map(str::to_string);
            self.link_hints.version = version;
            self.link_hints.detect_urls = config.detect_urls;
            self.link_hints.open_files = config.open_files;
            self.link_hints.detect_paths = config.detect_paths;
            self.link_hints.generation = generation;
            self.link_hints.cwd = cwd_owned;
            let ctx = crate::links::LinkContext {
                detect_urls: config.detect_urls,
                open_files: config.open_files,
                detect_paths: config.detect_paths,
                cwd: self.link_hints.cwd.as_deref(),
                home,
                local_host,
                platform: crate::links::platform(),
            };
            self.link_hints.view = crate::links::HintView::build_with(self.terminal.grid(), &ctx);
        }
        &self.link_hints.view
    }

    /// Re-query the foreground process group behind `$command` / `$cwd`.
    ///
    /// Called after this tab's PTY produced output: a job taking or
    /// releasing the terminal and a shell `cd` both echo through the tty,
    /// so the foreground pid and the shell's cwd are re-read exactly when
    /// they can change. `command` is only resolved when the pid changed;
    /// `cwd` is re-read every time (same pid, different directory) but
    /// always from the *shell* process, never the foreground job: `ls -R`
    /// and `find` walk with `fts(3)`, which `chdir`s through the tree and
    /// would otherwise flicker the label. Failed queries keep the last
    /// known value: a job that exited between `tcgetpgrp` and the lookup
    /// must not blank the label for a frame. While the shell owns the
    /// terminal the OSC 7 baseline is refreshed, so only reports emitted
    /// by a job itself count as live (see [`osc7_is_live`]).
    ///
    /// Returns whether the shell's cwd changed (a session-snapshot input)
    /// and whether job state changed (a tray-badge repaint input).
    pub(crate) fn refresh_title(&mut self) -> TitleRefresh {
        // Latency probe: this runs on the UI thread between echo and
        // paint, so a slow query delays every keystroke's frame.
        let start = Instant::now();
        let shell_pid = self.pty.shell_pid();
        let pgid = self.pty.foreground_pgid();
        if pgid != self.foreground.pgid {
            self.foreground.pgid = pgid;
            if let Some(command) = pgid.and_then(procinfo::command) {
                self.foreground.command = Some(command);
            }
        }
        // Combine OSC 133 prompt marks (when present) with kernel `tcgetpgrp`.
        // This tracks builtins, shell loops, async prompt helpers, and remote
        // SSH shells cleanly without any idle polling timer.
        let prompts = self.terminal.prompts();
        let running = job_is_running_with_prompt(
            pgid,
            shell_pid,
            prompts.phase(),
            prompts.has_command_lifecycle(),
        );
        let finished_version = prompts.finished_version();
        let command_finished = finished_version != self.last_finished_version;
        self.last_finished_version = finished_version;
        let mut chrome_changed = false;
        let mut job_ended = false;
        if running != self.running {
            self.running = running;
            chrome_changed = true;
            job_ended |= !running;
            // OSC 7501: a finished job's working/blocked/idle records are
            // stale; its done/error results stay until the tab is seen.
            if !running {
                self.terminal.end_job();
            }
        } else if command_finished && !running {
            job_ended = true;
            self.terminal.end_job();
        }
        let mut cwd_changed = false;
        if let Some(cwd) = shell_pid.or(pgid).and_then(procinfo::cwd)
            && self.foreground.cwd.as_ref() != Some(&cwd)
        {
            self.foreground.cwd = Some(cwd);
            cwd_changed = true;
        }
        // Every OSC 7 seen while the *local* shell owns the terminal is
        // accounted for; keep this strictly tied to `pgid == shell_pid` so a
        // remote SSH shell emitting OSC 133 + OSC 7 never clears its live
        // remote OSC 7 status or leaks local_cwd.
        let shell_foreground = shell_pid.is_some_and(|pid| pgid == Some(pid));
        if shell_foreground {
            self.foreground.cwd_baseline = self.terminal.cwd_version();
        }
        // Likewise titles: a prompt's own title (local or integrated remote)
        // never counts as a running job's, nor does a leftover from a finished job.
        if shell_foreground || !self.running {
            self.foreground.title_baseline = self.terminal.title_version();
        }
        let elapsed = start.elapsed();
        crate::perf::duration(crate::perf::Metric::TitleRefresh, elapsed);
        if elapsed >= Duration::from_millis(2) {
            log::debug!("slow refresh_title {elapsed:?}");
        }
        TitleRefresh {
            cwd_changed,
            chrome_changed,
            job_ended,
        }
    }

    /// The shell's last known working directory, for session snapshots.
    pub(crate) fn shell_cwd(&self) -> Option<&str> {
        self.foreground.cwd.as_deref().or(self.spawn_cwd.as_deref())
    }

    /// Last cached foreground command basename (fallback for hover tooltips
    /// when full command-line introspection is unavailable).
    pub(crate) fn cached_command(&self) -> Option<&str> {
        self.foreground.command.as_deref()
    }

    /// Current working directory for user actions (such as "Copy Path"):
    /// follows the same live-OSC-7 vs shell-cwd precedence as `$cwd` labels,
    /// returning the full unshortened path and falling back to `spawn_cwd`
    /// before the first kernel query.
    pub(crate) fn current_cwd(&self) -> Option<&str> {
        let shell_foreground = self
            .pty
            .shell_pid()
            .is_some_and(|pid| self.foreground.pgid == Some(pid));
        let osc7_live = osc7_is_live(
            self.terminal.cwd_version(),
            self.foreground.cwd_baseline,
            shell_foreground,
        );
        preferred_cwd(
            self.terminal.cwd().filter(|_| osc7_live),
            self.shell_cwd(),
            shell_foreground,
        )
    }

    /// Local base directory for resolving relative paths clicked in this tab.
    /// Returns `None` while a live remote `OSC 7` report (e.g., an integrated
    /// `ssh` session) owns the foreground, so remote paths never resolve
    /// against a local directory.
    pub(crate) fn local_cwd(&self, local_host: Option<&str>) -> Option<&str> {
        let shell_foreground = self
            .pty
            .shell_pid()
            .is_some_and(|pid| self.foreground.pgid == Some(pid));
        let osc7_live = osc7_is_live(
            self.terminal.cwd_version(),
            self.foreground.cwd_baseline,
            shell_foreground,
        );
        let osc7 = self.terminal.cwd().filter(|_| osc7_live);
        let osc7_local = self.terminal.cwd_host().is_local(local_host);
        local_cwd_for(osc7, osc7_local, self.shell_cwd(), shell_foreground)
    }

    /// Live foreground-job check for close confirmation: returns `Some(job)`
    /// when an active foreground process would be terminated, or `None` when
    /// the tab is idle at its shell prompt.
    ///
    /// Performs a live kernel check (`tcgetpgrp` + `procinfo::command`) rather
    /// than relying on the output-driven `self.running` cache, so silent
    /// foreground jobs (`sleep`, hung `ssh`, idle editors) are caught even
    /// without recent output. Root-owned jobs where `procinfo::command` returns
    /// `None` still return a job without a command. Falls back to cached state
    /// only when neither OS pid is available (headless stub PTYs in unit tests).
    pub(crate) fn live_foreground_job(&self) -> Option<ForegroundJob> {
        let shell_pid = self.pty.shell_pid();
        let pgid = self.pty.foreground_pgid();
        if shell_pid.is_some() || pgid.is_some() {
            if job_is_running(pgid, shell_pid) {
                return Some(match pgid.and_then(procinfo::executable_basename) {
                    Some(name) => ForegroundJob::live(name),
                    None => ForegroundJob::display_only(
                        (pgid == self.foreground.pgid)
                            .then(|| self.foreground.command.clone())
                            .flatten(),
                    ),
                });
            }
            // When the shell itself owns the TTY (e.g. a directly-configured
            // OSC 7501 program like `[shell] shell = "opencode"`), also honor
            // active working/blocked status unless a child job just returned
            // to the prompt silently.
            let shell_just_regained =
                self.running && shell_pid.is_some_and(|pid| pgid == Some(pid));
            if pgid.is_some() && !shell_just_regained {
                let status = self.terminal.status().summary();
                if status.working > 0 || status.blocked > 0 {
                    return Some(match pgid.and_then(procinfo::executable_basename) {
                        Some(name) => ForegroundJob::live(name),
                        None => ForegroundJob::display_only(self.foreground.command.clone()),
                    });
                }
            }
            return None;
        }
        // Stub PTYs have no kernel identity; the cached name is the only one.
        let status = self.terminal.status().summary();
        (self.running || status.working > 0 || status.blocked > 0).then(|| ForegroundJob {
            identified: cfg!(test) && self.foreground.command.is_some(),
            command: self.foreground.command.clone(),
        })
    }

    #[cfg(test)]
    pub(crate) fn set_cached_command_for_test(&mut self, command: Option<String>) {
        self.foreground.command = command;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unverified_cached_name_cannot_exclude_a_job() {
        let exclude = ["ssh".to_owned()];
        assert!(ForegroundJob::live("ssh".into()).is_excluded(&exclude));
        assert!(!ForegroundJob::display_only(Some("ssh".into())).is_excluded(&exclude));
    }
}
