//! Close confirmation model, live process inspection, and modal lifecycle.
//!
//! Pure app-level policy (zero GPU/window/egui dependency) shared by every
//! close and quit path: `Cmd+W` / `Ctrl+Shift+W`, strip/popover `×`, tab
//! context-menu single and bulk closes, `Cmd+Shift+W`, the OS window close
//! button, `Cmd+Q` / Quit menu, and macOS AppKit `applicationShouldTerminate:`.
//!
//! Targets are stored by stable [`Tab::id`] rather than vector index so natural
//! shell exits (`PtyEvent::Exit`) while the modal is open can never shift a
//! confirmed close onto an unrelated tab.

use crate::config::ConfirmCloseMode;

use super::App;

/// User-initiated close/quit operation waiting for confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PendingClose {
    /// Close a single tab (foreground or parked).
    Tab { id: u64 },
    /// Close one pane of a split tab (never its last pane: that is a tab close).
    Pane { tab: u64, pane: u64 },
    /// Bulk foreground close (`Close Other Tabs`, `Close Tabs to the Right`).
    /// `keep_id` is the anchor tab focused if the active tab is among `ids`.
    Tabs { keep_id: u64, ids: Vec<u64> },
    /// Close the window (`Cmd+Shift+W` or OS close button), saving the session.
    CloseWindow,
    /// Quit the application (`Cmd+Q`, Quit menu, Dock Quit / `Cmd+Tab → Q`),
    /// saving the session.
    Quit,
}

impl PendingClose {
    fn is_window_or_quit(&self) -> bool {
        matches!(self, Self::CloseWindow | Self::Quit)
    }
}

/// Snapshot of one tab whose active foreground process would be terminated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunningJob {
    pub tab_id: u64,
    /// The pane whose terminal the process owns.
    pub pane_id: u64,
    /// Executable basename of the foreground process group leader (`ssh`,
    /// `nvim`, `cargo`, `opencode`, …), or `None` when kernel lookup is
    /// unavailable (e.g. a root-owned `sudo` job).
    pub command: Option<String>,
    /// Rendered tab title for user context.
    pub label: String,
    /// True when the tab is parked in the background tray.
    pub background: bool,
}

impl RunningJob {
    /// Primary display name and optional secondary tab label (omitted when
    /// identical to the primary name so the row never stutters).
    pub(crate) fn display_parts(&self) -> (&str, Option<&str>) {
        let primary = self
            .command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Running process");
        let secondary = self.label.trim();
        let secondary = (!secondary.is_empty() && secondary != primary).then_some(secondary);
        (primary, secondary)
    }
}

/// Active close-confirmation modal state owned by [`App`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConfirmClose {
    pub action: PendingClose,
    /// Jobs shown in the modal: triggering jobs in `running` mode, or all
    /// detected jobs in `always` mode.
    pub jobs: Vec<RunningJob>,
    /// Running jobs on `[window] confirm_close_exclude` that didn't trigger
    /// this prompt but will still be terminated (`"running"` mode only).
    pub excluded: Vec<RunningJob>,
    /// Total number of tabs `action` would close.
    pub tab_count: usize,
}

/// Running jobs found for a close request, split by the exclusion list.
#[derive(Default)]
struct TargetJobs {
    triggering: Vec<RunningJob>,
    excluded: Vec<RunningJob>,
}

impl ConfirmClose {
    pub(crate) fn headline(&self) -> String {
        match &self.action {
            PendingClose::Tab { .. } => "Close this tab?".to_string(),
            PendingClose::Pane { .. } => "Close this pane?".to_string(),
            PendingClose::Tabs { .. } => {
                if self.tab_count == 1 {
                    "Close 1 tab?".to_string()
                } else {
                    format!("Close {} tabs?", self.tab_count)
                }
            }
            PendingClose::CloseWindow => "Close window?".to_string(),
            PendingClose::Quit => "Quit Cometty?".to_string(),
        }
    }

    pub(crate) fn summary(&self) -> String {
        match self.jobs.len() {
            0 => match &self.action {
                PendingClose::Tab { .. } => "This tab will be closed.".to_string(),
                PendingClose::Pane { .. } => "This pane will be closed.".to_string(),
                PendingClose::Tabs { .. } | PendingClose::CloseWindow | PendingClose::Quit => {
                    if self.tab_count == 1 {
                        "1 open tab will be closed.".to_string()
                    } else {
                        format!("{} open tabs will be closed.", self.tab_count)
                    }
                }
            },
            1 => match &self.action {
                PendingClose::Tab { .. } => {
                    "A running process in this tab will be terminated:".to_string()
                }
                PendingClose::Pane { .. } => {
                    "A running process in this pane will be terminated:".to_string()
                }
                PendingClose::Tabs { .. } | PendingClose::CloseWindow | PendingClose::Quit => {
                    "1 running process will be terminated:".to_string()
                }
            },
            n => format!("{n} running processes will be terminated:"),
        }
    }

    pub(crate) fn confirm_label(&self) -> &'static str {
        match &self.action {
            PendingClose::Tab { .. } => "Close Tab",
            PendingClose::Pane { .. } => "Close Pane",
            PendingClose::Tabs { .. } => {
                if self.tab_count == 1 {
                    "Close Tab"
                } else {
                    "Close Tabs"
                }
            }
            PendingClose::CloseWindow => "Close Window",
            PendingClose::Quit => "Quit",
        }
    }
}

/// Pure gating policy: whether `mode` requires confirmation given `running_jobs`
/// active foreground jobs across `tab_count` targeted tabs.
pub(crate) fn should_confirm(
    mode: ConfirmCloseMode,
    running_jobs: usize,
    tab_count: usize,
) -> bool {
    if tab_count == 0 {
        return false;
    }
    match mode {
        ConfirmCloseMode::Never => false,
        ConfirmCloseMode::Running => running_jobs > 0,
        ConfirmCloseMode::Always => true,
    }
}

impl App {
    fn close_jobs(
        &self,
        mode: ConfirmCloseMode,
        indices: &[usize],
        only_pane: Option<u64>,
    ) -> TargetJobs {
        let mut jobs = TargetJobs::default();
        if mode == ConfirmCloseMode::Never {
            return jobs;
        }
        for &i in indices {
            let Some(tab) = self.tabs.get(i) else {
                continue;
            };
            for pane in &tab.panes {
                if only_pane.is_some_and(|id| id != pane.id) {
                    continue;
                }
                if let Some(job) = pane.live_foreground_job() {
                    let list = if mode == ConfirmCloseMode::Running
                        && job.is_excluded(&self.config.window.confirm_close_exclude)
                    {
                        &mut jobs.excluded
                    } else {
                        &mut jobs.triggering
                    };
                    list.push(RunningJob {
                        tab_id: tab.id,
                        pane_id: pane.id,
                        command: job.command,
                        label: self.title_for_tab(i, tab),
                        background: tab.background,
                    });
                }
            }
        }
        jobs
    }

    fn open_confirm_close(&mut self, confirm: ConfirmClose) {
        self.dismiss_transient_chrome();
        if let Some(r) = self.renderer.as_mut() {
            r.surrender_egui_focus();
        }
        self.confirm_close = Some(confirm);
        self.sync_menu(false);
        self.request_redraw();
    }

    /// Guarded close for one tab by stable ID. Returns `true` when the last tab
    /// closed immediately and the caller should exit the event loop.
    pub(crate) fn request_close_tab(&mut self, id: u64) -> bool {
        if self.confirm_close.is_some() {
            return false;
        }
        let Some(index) = self.tab_index(id) else {
            return self.tabs.is_empty();
        };
        let mode = self.config.window.confirm_close_mode();
        let jobs = self.close_jobs(mode, &[index], None);
        if should_confirm(mode, jobs.triggering.len(), 1) {
            self.open_confirm_close(ConfirmClose {
                action: PendingClose::Tab { id },
                jobs: jobs.triggering,
                excluded: jobs.excluded,
                tab_count: 1,
            });
            return false;
        }
        self.close_tab(index)
    }

    /// Guarded close of one pane of a split tab by stable IDs. Returns `true`
    /// when the caller should exit the event loop (the pane was the tab's
    /// last and the tab was the last tab).
    pub(crate) fn request_close_pane(&mut self, tab_id: u64, pane_id: u64) -> bool {
        if self.confirm_close.is_some() {
            return false;
        }
        let Some(index) = self.tab_index(tab_id) else {
            return self.tabs.is_empty();
        };
        if self.tabs[index].pane(pane_id).is_none() {
            return false;
        }
        if self.tabs[index].panes.len() == 1 {
            return self.request_close_tab(tab_id);
        }
        let mode = self.config.window.confirm_close_mode();
        let jobs = self.close_jobs(mode, &[index], Some(pane_id));
        if should_confirm(mode, jobs.triggering.len(), 1) {
            self.open_confirm_close(ConfirmClose {
                action: PendingClose::Pane {
                    tab: tab_id,
                    pane: pane_id,
                },
                jobs: jobs.triggering,
                excluded: jobs.excluded,
                tab_count: 1,
            });
            return false;
        }
        self.close_pane(tab_id, pane_id)
    }

    /// `Cmd+W` / `Ctrl+Shift+W`: close the focused pane of a split tab, or
    /// the whole tab when it has a single pane. Returns `true` when the last
    /// tab closed and the caller should exit the event loop.
    pub(crate) fn request_close_active_pane(&mut self) -> bool {
        if self.confirm_close.is_some() {
            return false;
        }
        let Some((tab_id, pane_id, panes)) = self
            .active_tab()
            .map(|tab| (tab.id, tab.tree.focus(), tab.panes.len()))
        else {
            return true;
        };
        if panes <= 1 {
            return self.request_close_active_tab();
        }
        self.bg_popover_open = false;
        self.tab_menu = None;
        self.request_close_pane(tab_id, pane_id)
    }

    /// Guarded close for the active tab (`Cmd+W` / `Ctrl+Shift+W` / Shell menu).
    /// Returns `true` when the last tab closed immediately and the caller
    /// should exit the event loop.
    pub(crate) fn request_close_active_tab(&mut self) -> bool {
        if self.confirm_close.is_some() {
            return false;
        }
        self.bg_popover_open = false;
        self.tab_menu = None;
        let Some(id) = self.active_tab().map(|t| t.id) else {
            return true;
        };
        self.request_close_tab(id)
    }

    /// Guarded bulk close for foreground tabs other than `keep_id`.
    /// Parked background tabs are never targeted.
    pub(crate) fn request_close_other_tabs(&mut self, keep_id: u64) -> bool {
        if self.confirm_close.is_some() {
            return false;
        }
        let foreground = self.foreground_count();
        let Some(target) = self.tab_index(keep_id).filter(|&i| i < foreground) else {
            return false;
        };
        let indices: Vec<usize> = (0..foreground).filter(|&i| i != target).collect();
        self.request_close_foreground_tabs(keep_id, indices)
    }

    /// Guarded bulk close for foreground tabs to the right of `keep_id`.
    /// Parked background tabs are never targeted.
    pub(crate) fn request_close_tabs_to_right(&mut self, keep_id: u64) -> bool {
        if self.confirm_close.is_some() {
            return false;
        }
        let foreground = self.foreground_count();
        let Some(target) = self.tab_index(keep_id).filter(|&i| i < foreground) else {
            return false;
        };
        let indices: Vec<usize> = ((target + 1)..foreground).collect();
        self.request_close_foreground_tabs(keep_id, indices)
    }

    fn request_close_foreground_tabs(&mut self, keep_id: u64, indices: Vec<usize>) -> bool {
        if indices.is_empty() {
            return false;
        }
        let mode = self.config.window.confirm_close_mode();
        let jobs = self.close_jobs(mode, &indices, None);
        if should_confirm(mode, jobs.triggering.len(), indices.len()) {
            let ids: Vec<u64> = indices.iter().map(|&i| self.tabs[i].id).collect();
            let tab_count = ids.len();
            self.open_confirm_close(ConfirmClose {
                action: PendingClose::Tabs { keep_id, ids },
                jobs: jobs.triggering,
                excluded: jobs.excluded,
                tab_count,
            });
            return true;
        }
        self.close_foreground_tabs(keep_id, indices)
    }

    /// Guarded window close (`Cmd+Shift+W` or OS window close button).
    /// Returns `true` when the caller should exit the event loop now (leaving
    /// `self.tabs` populated so `exiting()` saves the session).
    pub(crate) fn request_close_window(&mut self) -> bool {
        self.request_exit_action(PendingClose::CloseWindow, false)
    }

    /// Guarded app quit (`Cmd+Q`, Quit menu, or macOS Dock Quit / `Cmd+Tab → Q`).
    /// When `activate_window` is true and a confirmation modal opens, unhides
    /// and focuses the window so the user sees the prompt.
    pub(crate) fn request_quit(&mut self, activate_window: bool) -> bool {
        self.request_exit_action(PendingClose::Quit, activate_window)
    }

    fn request_exit_action(&mut self, action: PendingClose, activate_window: bool) -> bool {
        if let Some(existing) = &self.confirm_close
            && existing.action.is_window_or_quit()
        {
            if activate_window {
                self.raise_window_for_confirm();
            }
            return false;
        }
        let tab_count = self.tabs.len();
        if tab_count == 0 {
            return true;
        }
        let mode = self.config.window.confirm_close_mode();
        let indices: Vec<usize> = (0..tab_count).collect();
        let jobs = self.close_jobs(mode, &indices, None);
        if should_confirm(mode, jobs.triggering.len(), tab_count) {
            self.open_confirm_close(ConfirmClose {
                action,
                jobs: jobs.triggering,
                excluded: jobs.excluded,
                tab_count,
            });
            if activate_window {
                self.raise_window_for_confirm();
            }
            return false;
        }
        // Escalated from a tab-close confirmation where no running job remained
        // (e.g. mode changed to Never): clear any stale dialog before exiting.
        self.confirm_close = None;
        true
    }

    fn raise_window_for_confirm(&self) {
        #[cfg(target_os = "macos")]
        crate::platform::terminate::activate_app();
        if let Some(window) = self.window.as_ref() {
            window.set_minimized(false);
            window.focus_window();
            window.request_redraw();
        }
    }

    /// Execute the pending close/quit action after user confirmation.
    /// Returns `true` when the caller should exit the event loop.
    pub(crate) fn confirm_pending_close(&mut self) -> bool {
        let Some(confirm) = self.confirm_close.take() else {
            return false;
        };
        let should_exit = match confirm.action {
            PendingClose::Tab { id } => match self.tab_index(id) {
                Some(index) => self.close_tab(index),
                None => self.tabs.is_empty(),
            },
            PendingClose::Pane { tab, pane } => self.close_pane(tab, pane),
            PendingClose::Tabs { keep_id, ids } => {
                let foreground = self.foreground_count();
                let mut indices: Vec<usize> = ids
                    .into_iter()
                    .filter_map(|id| self.tab_index(id).filter(|&i| i < foreground))
                    .collect();
                indices.sort_unstable();
                indices.dedup();
                if !indices.is_empty() {
                    self.close_foreground_tabs(keep_id, indices);
                }
                self.tabs.is_empty()
            }
            PendingClose::CloseWindow | PendingClose::Quit => true,
        };
        if !should_exit {
            self.sync_menu(false);
            self.request_redraw();
        }
        should_exit
    }

    /// Dismiss the confirmation modal without closing anything.
    pub(crate) fn cancel_pending_close(&mut self) {
        if self.confirm_close.take().is_some() {
            self.sync_menu(false);
            self.request_redraw();
        }
    }

    /// Reconcile an open confirmation modal after tabs exit naturally (or are
    /// otherwise removed): drops vanished tab IDs and auto-dismisses the modal
    /// if none of its targeted tabs survive.
    pub(crate) fn reconcile_confirm_close(&mut self) {
        let Some(confirm) = self.confirm_close.as_mut() else {
            return;
        };
        let foreground = self.tabs.iter().take_while(|t| !t.background).count();
        let tab_alive = |id: u64, fg_only: bool| -> bool {
            self.tabs
                .iter()
                .position(|t| t.id == id)
                .is_some_and(|i| !fg_only || i < foreground)
        };
        // A job dies with its pane even when the tab survives.
        let job_alive = |job: &RunningJob, fg_only: bool| -> bool {
            tab_alive(job.tab_id, fg_only)
                && self
                    .tabs
                    .iter()
                    .any(|t| t.id == job.tab_id && t.pane(job.pane_id).is_some())
        };
        let keep = match &mut confirm.action {
            PendingClose::Pane { tab, pane } => {
                let alive = self
                    .tabs
                    .iter()
                    .any(|t| t.id == *tab && t.panes.len() > 1 && t.pane(*pane).is_some());
                if alive {
                    confirm.jobs.retain(|job| job.pane_id == *pane);
                    confirm.excluded.retain(|job| job.pane_id == *pane);
                }
                alive
            }
            PendingClose::Tab { id } => {
                let alive = tab_alive(*id, false);
                if alive {
                    confirm.jobs.retain(|job| job_alive(job, false));
                    confirm.excluded.retain(|job| job_alive(job, false));
                }
                alive
            }
            PendingClose::Tabs { ids, .. } => {
                ids.retain(|&id| tab_alive(id, true));
                confirm.tab_count = ids.len();
                confirm.jobs.retain(|job| job_alive(job, true));
                confirm.excluded.retain(|job| job_alive(job, true));
                !ids.is_empty()
            }
            PendingClose::CloseWindow | PendingClose::Quit => {
                confirm.tab_count = self.tabs.len();
                confirm.jobs.retain(|job| job_alive(job, false));
                confirm.excluded.retain(|job| job_alive(job, false));
                !self.tabs.is_empty()
            }
        };
        if !keep {
            self.confirm_close = None;
            self.sync_menu(false);
            self.request_redraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{AppStartup, Tab};
    use crate::config::Config;
    use crate::logbuf::LogBuffer;
    use crate::pty::PtyEvent;
    use crate::term::Terminal;
    use crate::theme::Theme;
    use std::sync::{Arc, Mutex};

    type PtyOutput = Box<dyn Fn(PtyEvent)>;

    fn app_with_tabs(count: usize) -> (App, Vec<PtyOutput>) {
        let mut config = Config::default();
        config.update.enabled = false;
        config.tabbar.title_format = "$tab".into();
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
        let mut outputs: Vec<Box<dyn Fn(PtyEvent)>> = Vec::new();
        for id in 0..count {
            let (pty, output, _) = crate::pty::test_support::session();
            let terminal = Terminal::new(20, 4, Theme::default());
            app.tabs.push(Tab::new(id as u64, terminal, pty));
            outputs.push(Box::new(output));
        }
        app.next_tab_id = count as u64;
        app.spawned_any = count > 0;
        (app, outputs)
    }

    fn mark_running(tab: &mut Tab, command: Option<&str>) {
        tab.running = true;
        tab.set_cached_command_for_test(command.map(str::to_string));
    }

    #[test]
    fn should_confirm_matrix() {
        assert!(!should_confirm(ConfirmCloseMode::Never, 0, 1));
        assert!(!should_confirm(ConfirmCloseMode::Never, 2, 2));
        assert!(!should_confirm(ConfirmCloseMode::Running, 0, 2));
        assert!(should_confirm(ConfirmCloseMode::Running, 1, 2));
        assert!(!should_confirm(ConfirmCloseMode::Running, 1, 0));
        assert!(should_confirm(ConfirmCloseMode::Always, 0, 1));
        assert!(should_confirm(ConfirmCloseMode::Always, 2, 3));
        assert!(!should_confirm(ConfirmCloseMode::Always, 0, 0));
    }

    #[test]
    fn idle_tab_and_quit_close_immediately_under_default_running_mode() {
        let (mut app, _) = app_with_tabs(2);
        assert_eq!(
            app.config.window.confirm_close_mode(),
            ConfirmCloseMode::Running
        );
        assert!(!app.request_close_active_tab());
        assert!(app.confirm_close.is_none());
        assert_eq!(app.tabs.len(), 1);
        // Closing the final idle tab exits immediately.
        assert!(app.request_close_active_tab());
        assert!(app.tabs.is_empty());

        // Idle quit exits immediately with tabs intact (for session save).
        let (mut app, _) = app_with_tabs(2);
        assert!(app.request_quit(false));
        assert!(app.confirm_close.is_none());
        assert_eq!(app.tabs.len(), 2);
    }

    #[test]
    fn running_tab_prompts_on_close_and_respects_cancel_and_confirm() {
        let (mut app, _) = app_with_tabs(2);
        mark_running(&mut app.tabs[0], Some("vim"));
        app.active = 0;

        assert!(!app.request_close_active_tab());
        let confirm = app.confirm_close.as_ref().expect("confirmation opens");
        assert_eq!(confirm.action, PendingClose::Tab { id: 0 });
        assert_eq!(confirm.headline(), "Close this tab?");
        assert_eq!(confirm.confirm_label(), "Close Tab");
        assert_eq!(confirm.jobs.len(), 1);
        assert_eq!(confirm.jobs[0].command.as_deref(), Some("vim"));
        assert!(!confirm.jobs[0].background);
        assert_eq!(app.tabs.len(), 2, "tab is not closed before confirming");

        // Second Cmd+W while open is ignored (does not auto-confirm).
        assert!(!app.request_close_active_tab());
        assert!(app.confirm_close.is_some());
        assert_eq!(app.tabs.len(), 2);

        // Cancel leaves tabs intact.
        app.cancel_pending_close();
        assert!(app.confirm_close.is_none());
        assert_eq!(app.tabs.len(), 2);

        // Re-request and confirm: closes tab 0, keeps tab 1.
        assert!(!app.request_close_active_tab());
        assert!(!app.confirm_pending_close());
        assert!(app.confirm_close.is_none());
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].id, 1);

        // Last tab with a running job: confirming empties tabs and signals exit.
        mark_running(&mut app.tabs[0], Some("nvim"));
        assert!(!app.request_close_active_tab());
        assert!(app.confirm_pending_close());
        assert!(app.tabs.is_empty());
    }

    #[test]
    fn excluded_jobs_skip_confirm_for_tab_bulk_close_window_and_quit() {
        let (mut app, _) = app_with_tabs(4);
        mark_running(&mut app.tabs[1], Some("ssh"));
        mark_running(&mut app.tabs[2], Some("tmux"));
        mark_running(&mut app.tabs[3], Some("mosh-client"));
        app.park_tab(3);

        assert!(app.request_quit(false));
        assert!(app.request_close_window());
        assert!(!app.request_close_tab(1));
        assert!(app.request_close_other_tabs(0));
        assert!(app.confirm_close.is_none());
        assert_eq!(app.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [0, 3]);
    }

    #[test]
    fn exclusions_require_an_exact_name_and_an_empty_list_restores_the_prompt() {
        let (mut app, _) = app_with_tabs(3);
        app.config.window.confirm_close_exclude = vec!["sleep".into()];
        mark_running(&mut app.tabs[0], Some("sleep"));
        mark_running(&mut app.tabs[1], Some("Sleep"));
        mark_running(&mut app.tabs[2], None);
        assert!(!app.request_close_window());
        let confirm = app.confirm_close.as_ref().unwrap();
        assert_eq!(confirm.excluded[0].tab_id, 0);
        assert_eq!(
            confirm
                .jobs
                .iter()
                .map(|job| job.command.as_deref())
                .collect::<Vec<_>>(),
            [Some("Sleep"), None]
        );
        app.cancel_pending_close();

        app.config.window.confirm_close_exclude.clear();
        assert!(!app.request_close_tab(0));
        assert_eq!(app.confirm_close.as_ref().unwrap().jobs[0].tab_id, 0);
    }

    #[test]
    fn parked_running_tab_does_not_block_idle_foreground_close_but_blocks_quit_and_window_close() {
        let (mut app, _) = app_with_tabs(2);
        mark_running(&mut app.tabs[1], Some("cargo"));
        app.park_tab(1); // fg: [0 (idle)], bg: [1 (running cargo)]
        app.active = 0;

        // Quitting warns about the parked running process and marks it background.
        assert!(!app.request_quit(false));
        let confirm = app.confirm_close.as_ref().expect("quit prompts");
        assert_eq!(confirm.action, PendingClose::Quit);
        assert_eq!(confirm.headline(), "Quit Cometty?");
        assert_eq!(confirm.confirm_label(), "Quit");
        assert_eq!(confirm.jobs.len(), 1);
        assert_eq!(confirm.jobs[0].tab_id, 1);
        assert_eq!(confirm.jobs[0].command.as_deref(), Some("cargo"));
        assert!(confirm.jobs[0].background);
        app.cancel_pending_close();

        // CloseWindow also warns about the parked running process.
        assert!(!app.request_close_window());
        assert_eq!(
            app.confirm_close.as_ref().unwrap().action,
            PendingClose::CloseWindow
        );
        // Confirming CloseWindow signals exit while keeping tabs intact for session save.
        assert!(app.confirm_pending_close());
        assert_eq!(app.tabs.len(), 2);

        // Closing the idle foreground tab promotes the parked tab without prompting.
        assert!(!app.request_close_active_tab());
        assert!(app.confirm_close.is_none());
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].id, 1);
        assert!(!app.tabs[0].background);
    }

    #[test]
    fn bulk_close_checks_only_targeted_foreground_tabs_and_preserves_anchor_and_parked() {
        let (mut app, _) = app_with_tabs(4);
        mark_running(&mut app.tabs[2], Some("opencode"));
        mark_running(&mut app.tabs[3], Some("node"));
        app.park_tab(3); // fg: [0, 1, 2(opencode)], bg: [3(node)]

        // Close tabs to the right of tab 1 targets only tab 2 (running opencode).
        assert!(app.request_close_tabs_to_right(1));
        let confirm = app.confirm_close.as_ref().expect("prompts for tab 2");
        assert_eq!(
            confirm.action,
            PendingClose::Tabs {
                keep_id: 1,
                ids: vec![2],
            }
        );
        assert_eq!(confirm.jobs.len(), 1);
        assert_eq!(confirm.jobs[0].tab_id, 2);
        app.cancel_pending_close();

        // Close other tabs around tab 2 targets idle [0, 1] only -> closes immediately!
        assert!(app.request_close_other_tabs(2));
        assert!(app.confirm_close.is_none());
        assert_eq!(app.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn quit_escalates_tab_confirmation_and_ignores_duplicate_quit() {
        let (mut app, _) = app_with_tabs(2);
        mark_running(&mut app.tabs[0], Some("vim"));
        mark_running(&mut app.tabs[1], Some("nvim"));

        assert!(!app.request_close_tab(0));
        assert_eq!(
            app.confirm_close.as_ref().unwrap().action,
            PendingClose::Tab { id: 0 }
        );
        assert_eq!(app.confirm_close.as_ref().unwrap().jobs.len(), 1);

        // Escalating to Quit replaces the single-tab prompt with all running jobs.
        assert!(!app.request_quit(false));
        let confirm = app.confirm_close.as_ref().unwrap();
        assert_eq!(confirm.action, PendingClose::Quit);
        assert_eq!(confirm.jobs.len(), 2);

        // Another Quit while Quit is already open does not auto-confirm.
        assert!(!app.request_quit(false));
        assert!(app.confirm_close.is_some());
    }

    #[test]
    fn natural_exit_reconciles_and_dismisses_stale_confirmation_without_closing_neighbours() {
        let (mut app, outputs) = app_with_tabs(2);
        mark_running(&mut app.tabs[0], Some("cargo"));

        assert!(!app.request_close_tab(0));
        assert!(app.confirm_close.is_some());

        // Tab 0's shell exits naturally while the modal is open.
        outputs[0](PtyEvent::Exit);
        app.pty_schedule.begin_turn();
        assert!(!app.drain_pty());
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].id, 1);
        assert!(
            app.confirm_close.is_none(),
            "vanished target auto-dismisses modal"
        );
    }

    #[test]
    fn bulk_confirmation_reconciles_vanished_tab_and_closes_only_survivors() {
        let (mut app, outputs) = app_with_tabs(4);
        mark_running(&mut app.tabs[1], Some("ssh"));
        mark_running(&mut app.tabs[2], Some("make"));

        assert!(app.request_close_tabs_to_right(0));
        assert_eq!(app.confirm_close.as_ref().unwrap().tab_count, 3);
        assert_eq!(app.confirm_close.as_ref().unwrap().jobs.len(), 1);
        assert_eq!(app.confirm_close.as_ref().unwrap().excluded[0].tab_id, 1);

        // Tab 1 exits naturally while the modal is open.
        outputs[1](PtyEvent::Exit);
        app.pty_schedule.begin_turn();
        assert!(!app.drain_pty());
        let confirm = app.confirm_close.as_ref().expect("tabs 2 & 3 remain");
        assert_eq!(confirm.tab_count, 2);
        assert_eq!(confirm.jobs.len(), 1);
        assert_eq!(confirm.jobs[0].tab_id, 2);
        assert!(confirm.excluded.is_empty());

        // Confirming closes surviving tabs 2 & 3 and keeps anchor tab 0.
        assert!(!app.confirm_pending_close());
        assert_eq!(app.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [0]);
    }

    #[test]
    fn always_and_never_modes_override_running_detection() {
        let (mut app, _) = app_with_tabs(2);
        app.config.window.confirm_close = "always".into();
        assert!(!app.request_close_active_tab());
        let confirm = app
            .confirm_close
            .as_ref()
            .expect("always prompts even when idle");
        assert!(confirm.jobs.is_empty());
        assert_eq!(confirm.summary(), "This tab will be closed.");
        app.cancel_pending_close();

        mark_running(&mut app.tabs[0], Some("ssh"));
        assert!(!app.request_close_active_tab());
        let confirm = app
            .confirm_close
            .as_ref()
            .expect("always ignores exclusions");
        assert_eq!(confirm.jobs[0].command.as_deref(), Some("ssh"));
        assert!(confirm.excluded.is_empty());
        app.cancel_pending_close();

        app.config.window.confirm_close = "never".into();
        mark_running(&mut app.tabs[1], Some("nvim"));
        assert!(!app.request_close_active_tab());
        assert!(app.confirm_close.is_none());
        assert_eq!(app.tabs.len(), 1);
        assert!(app.request_quit(false));
        assert!(app.confirm_close.is_none());
    }

    #[test]
    fn display_parts_handles_missing_and_duplicate_labels() {
        let with_context = RunningJob {
            tab_id: 1,
            pane_id: 1,
            command: Some("ssh".into()),
            label: "ssh | ~/dev".into(),
            background: false,
        };
        assert_eq!(with_context.display_parts(), ("ssh", Some("ssh | ~/dev")));

        let duplicate = RunningJob {
            tab_id: 2,
            pane_id: 2,
            command: Some("nvim".into()),
            label: "nvim".into(),
            background: false,
        };
        assert_eq!(duplicate.display_parts(), ("nvim", None));

        let unknown_cmd = RunningJob {
            tab_id: 3,
            pane_id: 3,
            command: None,
            label: "Tab 3".into(),
            background: true,
        };
        assert_eq!(
            unknown_cmd.display_parts(),
            ("Running process", Some("Tab 3"))
        );
    }

    #[test]
    fn osc7501_working_or_blocked_triggers_confirmation() {
        let (mut app, _) = app_with_tabs(1);
        app.tabs[0]
            .terminal
            .feed(b"\x1b]7501;state=working:id=s1:app=opencode\x1b\\");
        assert!(!app.request_close_active_tab());
        assert!(app.confirm_close.is_some());
        app.cancel_pending_close();
    }

    #[cfg(unix)]
    #[test]
    fn live_kernel_check_detects_silent_foreground_job_and_skips_idle_shell() {
        use std::time::{Duration, Instant};

        // Spawn an interactive shell running a silent foreground sleep:
        // even without calling `Tab::refresh_title`, the live `tcgetpgrp`
        // probe must detect `sleep` and trigger close confirmation.
        let mut cfg = Config::default();
        cfg.update.enabled = false;
        cfg.shell.shell = "/bin/sh -i".to_string();
        let pty = crate::pty::PtySession::spawn_with_size(80, 24, || {}, &cfg, None)
            .expect("spawn unix pty");
        let terminal = Terminal::new(80, 24, Theme::default());
        let mut app = App::new(
            None,
            Theme::default(),
            cfg,
            AppStartup {
                config_path_override: None,
                cli_theme: None,
                config_corrupt: false,
            },
            Arc::new(Mutex::new(LogBuffer::new(16))),
        );
        app.tabs.push(Tab::new(0, terminal, pty));
        app.next_tab_id = 1;
        app.spawned_any = true;

        // Wait briefly for the interactive shell to become foreground leader.
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let (Some(shell), Some(pgid)) = (
                app.tabs[0].pty.shell_pid(),
                app.tabs[0].pty.foreground_pgid(),
            ) && shell == pgid
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            app.tabs[0].live_foreground_job().is_none(),
            "idle shell prompt must not report a running foreground job"
        );

        // Launch a silent foreground job without running `refresh_title`.
        assert!(app.tabs[0].pty.write(b"sleep 30\n".to_vec()));
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut detected = None;
        while Instant::now() < deadline {
            if let Some(cmd) = app.tabs[0].live_foreground_job() {
                detected = Some(cmd);
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let cmd = detected.expect("live tcgetpgrp probe must catch silent foreground sleep");
        assert!(
            !app.tabs[0].running,
            "cache was never refreshed, proving the live probe caught it"
        );
        if let Some(name) = cmd.command {
            assert!(
                name.contains("sleep"),
                "expected sleep command name, got {name:?}"
            );
        }

        // Requesting close must now prompt rather than killing `sleep`.
        assert!(!app.request_close_active_tab());
        assert!(app.confirm_close.is_some());
        assert_eq!(app.tabs.len(), 1);

        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            app.cancel_pending_close();
            app.config.window.confirm_close_exclude.push("sleep".into());
            assert!(app.request_close_active_tab());
            assert!(app.confirm_close.is_none());
            assert!(app.tabs.is_empty());
        }

        // Clean up the spawned child promptly via supervisor.
        app.tabs.clear();
        crate::pty::finish_shutdown();
    }
}
