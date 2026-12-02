//! "What's new" window state and its launch/menu wiring
//! ([`crate::renderer::whatsnew_ui`] draws it).
//!
//! The rule for when to show it, and the changelog parsing, are pure and live
//! in [`crate::whatsnew`]. This module owns the open window, mirrors the
//! Logs window's gating (it is chrome the pointer must not reach through),
//! and writes the last-seen marker on a detached thread when the window is
//! closed, so a crash before that shows it again.

use std::path::PathBuf;

use crate::app::App;
use crate::update::version::{Version, parse_plain};
use crate::whatsnew::{self, Block, Decision, WhatsNew};

/// An open window: the versions it lists, their parsed Markdown, and the
/// marker to update on close.
pub(crate) struct WhatsNewWindow {
    pub(crate) view: WhatsNew<'static>,
    /// `sections[i]` is `view.entries[i]`'s body, parsed once at open.
    pub(crate) sections: Vec<Vec<Block<'static>>>,
    /// The marker file to record `view.running` in on close; `None` for a
    /// window the user reopened from the menu (nothing new to record).
    record: Option<PathBuf>,
    /// The close button or title-bar `x` was used this frame.
    pub(crate) closed: bool,
    /// A link clicked this frame, opened by the app through the allowlist.
    pub(crate) link: Option<String>,
}

impl WhatsNewWindow {
    pub(crate) fn new(view: WhatsNew<'static>, record: Option<PathBuf>) -> Self {
        let sections = view
            .entries
            .iter()
            .map(|entry| whatsnew::parse_blocks(entry.body))
            .collect();
        Self {
            view,
            sections,
            record,
            closed: false,
            link: None,
        }
    }

    /// What closing must record: `(marker, running version)`, or `None`.
    pub(crate) fn into_record(self) -> Option<(PathBuf, Version)> {
        self.record.map(|path| (path, self.view.running))
    }
}

impl App {
    /// End of `resumed`: decide from the marker and the embedded changelog
    /// whether this launch shows the window, records silently, or does
    /// nothing. Reads one tiny file, like the session snapshot load.
    pub(crate) fn start_whatsnew(&mut self) {
        let Some(running) = parse_plain(crate::update::RUNNING_VERSION) else {
            return;
        };
        let Some(path) = whatsnew::marker_path() else {
            return;
        };
        let stored = whatsnew::read_marker(&path);
        let entries = whatsnew::parse_entries(whatsnew::CHANGELOG);
        match whatsnew::decide(stored.as_deref(), running, &entries) {
            Decision::Nothing => {}
            Decision::RecordOnly => whatsnew::spawn_record(path, running),
            Decision::Show(view) => {
                log::info!(
                    target: whatsnew::TARGET,
                    "showing {} changelog entries up to {running}",
                    view.entries.len()
                );
                self.whatsnew = Some(WhatsNewWindow::new(view, Some(path)));
                self.request_redraw_now();
            }
        }
    }

    /// Help → What's New…: the running version's notes, without touching the
    /// marker. Reopening replaces a window already showing.
    pub(crate) fn open_whatsnew_from_menu(&mut self) {
        let Some(running) = parse_plain(crate::update::RUNNING_VERSION) else {
            return;
        };
        let entries = whatsnew::parse_entries(whatsnew::CHANGELOG);
        let Some(view) = whatsnew::current(running, &entries) else {
            log::debug!(target: whatsnew::TARGET, "no changelog entry for {running}");
            return;
        };
        // A launch popup still open keeps its marker duty.
        let record = self.whatsnew.take().and_then(|w| w.record);
        self.whatsnew = Some(WhatsNewWindow::new(view, record));
        self.request_redraw_now();
    }

    /// After the frame: opens a clicked link and closes the window when asked.
    pub(crate) fn after_whatsnew_frame(&mut self) {
        let Some(window) = self.whatsnew.as_mut() else {
            return;
        };
        if let Some(url) = window.link.take() {
            match crate::links::open(&url) {
                Ok(pid) => log::info!(target: whatsnew::TARGET, "opened {url:?} (pid {pid})"),
                Err(e) => log::debug!(target: whatsnew::TARGET, "did not open {url:?}: {e:?}"),
            }
        }
        if window.closed {
            self.close_whatsnew();
        }
    }

    /// Closes the window and records the version as seen.
    pub(crate) fn close_whatsnew(&mut self) {
        if let Some((path, version)) = self.whatsnew.take().and_then(WhatsNewWindow::into_record) {
            whatsnew::spawn_record(path, version);
        }
        // Egui keyboard focus may linger from the window's widgets.
        if let Some(r) = self.renderer.as_mut() {
            r.surrender_egui_focus();
        }
        self.request_redraw_now();
    }

    fn request_redraw_now(&self) {
        if let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::whatsnew::{Entry, current};

    fn v(major: u64, minor: u64, patch: u64) -> Version {
        Version {
            major,
            minor,
            patch,
        }
    }

    fn view() -> WhatsNew<'static> {
        let entries = vec![
            Entry {
                version: v(0, 3, 5),
                date: "2026-12-01",
                body: "### Features\n\n- **a:** one\n",
            },
            Entry {
                version: v(0, 3, 4),
                date: "2026-11-30",
                body: "- two\n",
            },
        ];
        WhatsNew {
            running: v(0, 3, 5),
            entries,
            more: false,
        }
    }

    #[test]
    fn sections_are_parsed_per_entry_at_open() {
        let w = WhatsNewWindow::new(view(), None);
        assert_eq!(w.sections.len(), 2);
        assert!(matches!(w.sections[0][0], Block::Heading("Features")));
        assert!(matches!(w.sections[1][0], Block::Bullet(_)));
        assert!(!w.closed && w.link.is_none());
    }

    #[test]
    fn closing_records_exactly_the_running_version_for_a_launch_popup() {
        let path = PathBuf::from("/state/cometty/last-version");
        let w = WhatsNewWindow::new(view(), Some(path.clone()));
        assert_eq!(w.into_record(), Some((path, v(0, 3, 5))));
        // A menu-opened window has nothing to record.
        assert_eq!(WhatsNewWindow::new(view(), None).into_record(), None);
    }

    #[test]
    fn the_menu_window_shows_the_current_entry_only() {
        let all = whatsnew::parse_entries(whatsnew::CHANGELOG);
        let running = parse_plain(crate::update::RUNNING_VERSION).unwrap();
        let view = current(running, &all).expect("the running version has an entry");
        let w = WhatsNewWindow::new(view, None);
        assert_eq!(w.view.entries.len(), 1);
        assert_eq!(w.view.entries[0].version, running);
        assert!(!w.sections[0].is_empty());
    }
}
