mod control;
mod osc;
mod parser;

#[cfg(test)]
mod throughput_bench;
#[cfg(test)]
mod throughput_tests;

use base64::Engine as _;
use parser::BoundedParser;

use crate::grid::{CursorStyle, Grid, MouseMode};
use crate::theme::Theme;

/// Clipboard request decoded from `OSC 52`. `Terminal` never touches the
/// system clipboard itself; the app drains these after each feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardOp {
    /// `OSC 52 ; target ; base64` — write the decoded text.
    Set(String),
    /// `OSC 52 ; target ; ?` — reply with clipboard contents when allowed.
    Query,
}

/// Largest decoded `OSC 52` payload accepted, in bytes. Anything bigger is
/// logged and dropped (clipboard writes are not a bulk transfer channel).
pub const MAX_CLIPBOARD_BYTES: usize = 1 << 20;

/// `OSC 52` reply carrying clipboard `text` (ST-terminated, `c` target).
pub fn osc52_reply(text: &str) -> Vec<u8> {
    let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    let mut out = Vec::with_capacity(encoded.len() + 8);
    out.extend_from_slice(b"\x1b]52;c;");
    out.extend_from_slice(encoded.as_bytes());
    out.extend_from_slice(b"\x1b\\");
    out
}

/// Largest `OSC 7` authority hostname retained, in bytes (DNS limit).
/// Longer authorities are recorded as [`CwdHost::Oversized`] without copying
/// the remaining bytes, and treated as non-local.
const MAX_CWD_HOST_BYTES: usize = 255;

/// Authority host from an `OSC 7` `file://host/path` report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CwdHost {
    #[default]
    Empty,
    Named(String),
    Oversized,
}

impl CwdHost {
    /// True when this authority refers to the local machine (empty host,
    /// `localhost`, or matching `local_host`).
    pub fn is_local(&self, local_host: Option<&str>) -> bool {
        match self {
            Self::Empty => true,
            Self::Named(host) => crate::links::is_local_file_host(host, local_host),
            Self::Oversized => false,
        }
    }
}

pub struct Terminal {
    grid: Grid,
    parser: BoundedParser,
    // Pending wrap: true when cursor is past right margin and next printable should wrap first.
    pending_wrap: bool,
    // Last OSC 0/1/2 title set by the shell; empty when none seen.
    // Drives tab-bar labels (falls back to `Tab N`).
    title: String,
    // Last OSC 7 working directory set by the shell, when it reports one.
    // Fallback source for the `$cwd` label variable.
    cwd: Option<String>,
    // Authority host from the last OSC 7 report, so local path resolution can
    // tell a local tool's directory apart from a remote SSH host's.
    cwd_host: CwdHost,
    // Monotonic count of OSC 7 reports, so the tab label can tell a live
    // report (a running job's own directory) from one left behind by a
    // finished job.
    cwd_version: u64,
    // Monotonic count of OSC 0/1/2 reports (and resets), so the tab label
    // can tell a title the running job set from one left behind.
    title_version: u64,
    max_title_chars: usize,
    // OSC 7501 Program Status records. Terminal-owned (not per screen);
    // RIS and replay clear them, the app drops job-scoped ones on exit.
    status: crate::progstatus::ProgramStatus,
    // OSC 133 semantic prompt marks and command blocks (primary screen only;
    // alt-screen marks are ignored, RIS and replay clear them).
    prompts: crate::prompt::PromptTracker,
    // Primary screen reflowed while the alt screen was active; remap prompt
    // mark visual lines as soon as we exit the alt screen.
    prompts_need_remap: bool,
    // Set by BEL, OSC 9 / 777 notifications and OSC 7501 attention
    // transitions; drained by `take_attention` after each feed.
    pending_attention: bool,
    // Last graphic character emitted via `print`, for `REP` (`CSI n b`).
    // Control sequences never clear it; only a new graphic updates it.
    last_graphic: Option<char>,
    // Bytes queued for the PTY (DA / CPR / DSR / DECRQM replies).
    // Drained by `take_response` in the app's PTY loop.
    pending_response: Vec<u8>,
    // Clipboard requests queued by OSC 52, drained by the app (which owns
    // the arboard handle and the OSC 52 policy).
    pending_clipboard: Vec<ClipboardOp>,
}

impl Terminal {
    #[allow(dead_code)]
    pub fn new(cols: usize, rows: usize, theme: Theme) -> Self {
        Self::new_with_config(cols, rows, theme, &crate::config::Config::default())
    }

    pub fn new_with_config(
        cols: usize,
        rows: usize,
        theme: Theme,
        config: &crate::config::Config,
    ) -> Self {
        Self {
            grid: Grid::new_with_config(cols, rows, theme, config),
            parser: BoundedParser::new(),
            pending_wrap: false,
            title: String::new(),
            cwd: None,
            cwd_host: CwdHost::Empty,
            cwd_version: 0,
            title_version: 0,
            max_title_chars: config.terminal.max_title_chars.max(1),
            status: crate::progstatus::ProgramStatus::default(),
            prompts: crate::prompt::PromptTracker::default(),
            prompts_need_remap: false,
            pending_attention: false,
            last_graphic: None,
            pending_response: Vec::new(),
            pending_clipboard: Vec::new(),
        }
    }

    /// Last `OSC 0/1/2` title reported by the shell, or empty.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Last `OSC 7` working directory reported by the shell, when any.
    /// Source for the tab label's `$cwd` alongside the kernel-reported
    /// shell cwd (see `app::tab::preferred_cwd`).
    pub fn cwd(&self) -> Option<&str> {
        self.cwd.as_deref()
    }

    /// Authority host from the last `OSC 7` report; see [`CwdHost::is_local`].
    pub fn cwd_host(&self) -> &CwdHost {
        &self.cwd_host
    }

    /// Monotonic count of `OSC 7` reports; see [`Self::cwd`].
    pub fn cwd_version(&self) -> u64 {
        self.cwd_version
    }

    /// Monotonic count of `OSC 0/1/2` reports and RIS resets; see
    /// `app::tab::title_is_live`.
    pub fn title_version(&self) -> u64 {
        self.title_version
    }

    /// `OSC 7501` records reported by programs in this terminal.
    pub fn status(&self) -> &crate::progstatus::ProgramStatus {
        &self.status
    }

    /// `OSC 133` semantic prompt marks and command lifecycle for this terminal.
    pub fn prompts(&self) -> &crate::prompt::PromptTracker {
        &self.prompts
    }

    /// Visible `OSC 133` exit-status indicators projected onto viewport rows.
    pub fn prompt_marks_view(
        &self,
        mode: crate::prompt::PromptIndicatorMode,
    ) -> crate::prompt::PromptMarksView {
        self.prompts.view(&self.grid, mode)
    }

    /// Hovered gutter indicator on visible `view_row`, if any.
    pub fn prompt_hover_at(
        &self,
        view_row: usize,
        mode: crate::prompt::PromptIndicatorMode,
    ) -> Option<crate::prompt::PromptGutterHover> {
        let mark = self.prompts.mark_at_view_row(&self.grid, view_row, mode)?;
        let has_output = self.prompts.output_range_for(&mark, &self.grid).is_some();
        Some(crate::prompt::PromptGutterHover {
            view_row,
            status: mark.status,
            has_output,
        })
    }

    /// Scroll up to the previous `OSC 133` prompt mark above the viewport top.
    pub fn jump_prev_prompt(&mut self) -> bool {
        let Some(offset) = self.prompts.prev_prompt_offset(&self.grid) else {
            return false;
        };
        self.scroll_to_offset(offset)
    }

    /// Scroll down to the next `OSC 133` prompt mark (or live bottom).
    pub fn jump_next_prompt(&mut self) -> bool {
        let Some(offset) = self.prompts.next_prompt_offset(&self.grid) else {
            return false;
        };
        self.scroll_to_offset(offset)
    }

    pub fn can_jump_prev_prompt(&self) -> bool {
        self.prompts.prev_prompt_offset(&self.grid).is_some()
    }

    pub fn can_jump_next_prompt(&self) -> bool {
        self.prompts.next_prompt_offset(&self.grid).is_some()
    }

    /// Global range for the target command's output (keyboard/menu actions).
    pub fn target_command_output(&self) -> Option<crate::prompt::OutputRange> {
        self.prompts.target_output_range(&self.grid)
    }

    /// Global range for the command whose indicator sits on visible `view_row`.
    pub fn command_output_for_gutter_row(
        &self,
        view_row: usize,
        mode: crate::prompt::PromptIndicatorMode,
    ) -> Option<crate::prompt::OutputRange> {
        let mark = self.prompts.mark_at_view_row(&self.grid, view_row, mode)?;
        self.prompts.output_range_for(&mark, &self.grid)
    }

    /// Global range for the command covering global line `global` (quad-click).
    pub fn command_output_at_global(&self, global: usize) -> Option<crate::prompt::OutputRange> {
        let abs_line = self.grid.history_dropped() + global as u64;
        self.prompts.output_range_at(&self.grid, abs_line)
    }

    /// The foreground job exited: drop its job-scoped status records.
    /// Returns whether any record went away.
    pub fn end_job(&mut self) -> bool {
        self.status.end_job()
    }

    /// The user has seen this terminal: `done`/`error` results are read.
    pub fn acknowledge_status(&mut self) -> bool {
        self.status.acknowledge()
    }

    /// Take the "something wants attention" flag raised since the last call
    /// (BEL, OSC 9 / 777 notification, OSC 7501 attention transition).
    pub fn take_attention(&mut self) -> bool {
        std::mem::take(&mut self.pending_attention)
    }

    #[allow(dead_code)]
    pub fn theme(&self) -> Theme {
        self.grid.theme()
    }

    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    pub fn cols(&self) -> usize {
        self.grid.cols()
    }

    pub fn rows(&self) -> usize {
        self.grid.rows()
    }

    pub fn cursor_visible(&self) -> bool {
        self.grid.cursor_enabled()
    }

    pub fn cursor_style(&self) -> CursorStyle {
        self.grid.cursor_style()
    }

    #[allow(dead_code)]
    pub fn bracketed_paste(&self) -> bool {
        self.grid.bracketed_paste()
    }

    pub fn cursor_app_mode(&self) -> bool {
        self.grid.cursor_app_mode()
    }

    pub fn keypad_app_mode(&self) -> bool {
        self.grid.keypad_app_mode()
    }

    pub fn mouse_mode(&self) -> MouseMode {
        self.grid.mouse_mode()
    }

    pub fn mouse_sgr(&self) -> bool {
        self.grid.mouse_sgr()
    }

    pub fn focus_report(&self) -> bool {
        self.grid.focus_report()
    }

    pub fn in_sync(&self) -> bool {
        self.grid.in_sync()
    }

    #[allow(dead_code)]
    pub fn is_alt(&self) -> bool {
        self.grid.is_alt()
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let old_cols = self.grid.cols();
        self.pending_wrap = self
            .grid
            .resize_with_pending_wrap(cols, rows, self.pending_wrap);
        self.prompts.prune(self.grid.history_dropped());
        if self.grid.is_alt() {
            if old_cols != self.grid.cols() {
                self.prompts_need_remap = true;
            }
        } else if old_cols != self.grid.cols() {
            self.prompts.remap_after_reflow(&self.grid);
            self.prompts_need_remap = false;
        } else {
            let abs_end = self.grid.history_dropped() + self.grid.total_lines() as u64;
            self.prompts.truncate_after(abs_end);
        }
        self.last_graphic = None;
    }

    /// History plus primary screen as replayable VT text; see
    /// [`Grid::dump_primary`].
    pub fn dump_scrollback(&self) -> Vec<u8> {
        self.grid.dump_primary()
    }

    /// Feed a saved dump into a fresh terminal, streamed in 64 KiB chunks
    /// (`feed` handles arbitrary splits). It is not program output: any
    /// reply or clipboard request it provokes is dropped after every chunk
    /// (a tampered file must not type into the shell), and an unterminated
    /// string or open style/link ends with it, even when a read error stops
    /// the replay early.
    pub fn replay(&mut self, mut dump: impl std::io::Read) -> std::io::Result<()> {
        let mut chunk = [0u8; 64 * 1024];
        let result = loop {
            match dump.read(&mut chunk) {
                Ok(0) => break Ok(()),
                Ok(n) => {
                    self.feed(&chunk[..n]);
                    self.pending_response.clear();
                    self.pending_clipboard.clear();
                    self.pending_attention = false;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => break Err(e),
            }
        };
        self.feed(b"\x1b\\\x1b[0m\x1b]8;;\x1b\\");
        self.pending_response = Vec::new();
        self.pending_clipboard = Vec::new();
        // Restored history is not a live program: no status, no alerts, no prompt state.
        self.pending_attention = false;
        self.status.clear();
        self.prompts.clear();
        self.prompts_need_remap = false;
        result
    }

    /// Take queued PTY reply bytes (DA / CPR / DSR / DECRQM).
    /// The app writes the result back via `PtySession::write`.
    pub fn take_response(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pending_response)
    }

    /// Take queued `OSC 52` clipboard requests. The app owns the system
    /// clipboard and the read/write policy, so the terminal only queues.
    pub fn take_clipboard(&mut self) -> Vec<ClipboardOp> {
        std::mem::take(&mut self.pending_clipboard)
    }

    fn push_response(&mut self, bytes: &[u8]) {
        self.pending_response.extend_from_slice(bytes);
    }

    /// Cursor position report values, 1-based. With origin mode the row is
    /// relative to the scroll-region top (matching `H` / `d` handling).
    fn cpr_position(&self) -> (usize, usize) {
        let cursor = self.grid.cursor();
        let row = if self.grid.origin_mode() {
            cursor
                .y
                .saturating_sub(self.grid.scroll_region().0)
                .saturating_add(1)
        } else {
            cursor.y.saturating_add(1)
        };
        (row, cursor.x.saturating_add(1))
    }

    /// Live-apply a theme change without touching history caps or search
    /// content versions.
    pub fn set_theme(&mut self, theme: Theme) {
        self.grid.set_theme(theme);
    }

    /// Live-apply settings changes to an existing session: theme plus
    /// terminal tuning. Shell/cwd/term intentionally stay with the
    /// spawned process (new tabs pick those up).
    pub fn apply_config(&mut self, theme: Theme, config: &crate::config::Config) {
        self.grid.set_theme(theme);
        self.grid.apply_terminal_config(&config.terminal);
        self.prompts.prune(self.grid.history_dropped());
        self.max_title_chars = config.terminal.max_title_chars.max(1);
        let keep = self.title.chars().count().min(self.max_title_chars);
        if keep < self.title.chars().count() {
            self.title = self.title.chars().take(keep).collect();
        }
        if let Some(cwd) = self.cwd.as_ref()
            && cwd.chars().count() > self.max_title_chars
        {
            self.cwd = Some(cwd.chars().take(self.max_title_chars).collect());
        }
    }

    pub fn scroll_offset(&self) -> usize {
        self.grid.scroll_offset()
    }

    pub fn scroll_by(&mut self, delta: isize) -> bool {
        let changed = self.grid.scroll_by(delta);
        if changed {
            self.pending_wrap = false;
        }
        changed
    }

    pub fn scroll_to_top(&mut self) -> bool {
        self.grid.scroll_to_top()
    }

    pub fn scroll_to_bottom(&mut self) -> bool {
        self.grid.scroll_to_bottom()
    }

    pub fn scroll_to_offset(&mut self, offset: usize) -> bool {
        let changed = self.grid.scroll_to_offset(offset);
        if changed {
            self.pending_wrap = false;
        }
        changed
    }

    /// Clear the primary screen's scrollback history and return to the live
    /// bottom. No-op while the alternate screen is active or when history and
    /// scroll offset are already empty. Returns true when anything changed.
    pub fn clear_scrollback(&mut self) -> bool {
        if self.grid.is_alt() || (self.grid.scrollback_len() == 0 && self.grid.scroll_offset() == 0)
        {
            return false;
        }
        self.grid.clear_scrollback();
        self.prompts.prune(self.grid.history_dropped());
        true
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        // vte::Parser::advance borrows both parser and performer; swap parser
        // out to satisfy the borrow checker while preserving state.
        let mut parser = std::mem::replace(&mut self.parser, BoundedParser::new());
        parser.advance(self, bytes);
        self.parser = parser;
        self.prompts.prune(self.grid.history_dropped());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;
    use vte::Params;

    pub(super) fn feed_str(t: &mut Terminal, s: &str) {
        t.feed(s.as_bytes());
    }

    pub(super) fn test_terminal(cols: usize, rows: usize) -> Terminal {
        Terminal::new(cols, rows, Theme::default())
    }

    #[test]
    fn program_status_reports_are_stored_and_split_safe() {
        use crate::progstatus::State;
        let mut t = test_terminal(10, 3);
        let report = b"\x1b]7501;state=blocked:kind=permission:id=ses_1\x1b\\";
        // Byte-at-a-time splits must parse exactly like one chunk.
        for byte in report {
            t.feed(std::slice::from_ref(byte));
        }
        assert_eq!(t.status().state("ses_1"), Some(State::Blocked));
        assert!(t.take_attention(), "entering blocked wants attention");
        assert!(!t.take_attention(), "taken once");
        feed_str(&mut t, "\x1b]7501;state=blocked:id=ses_1\x07");
        assert!(!t.take_attention(), "same state is not a transition");
        // Invalid reports leave the record untouched.
        feed_str(&mut t, "\x1b]7501;state=done:id=ses_1:msg=a\x1b\\");
        assert_eq!(t.status().state("ses_1"), Some(State::Blocked));
        assert!(t.take_response().is_empty());
    }

    #[test]
    fn program_status_query_reply_echoes_no_report_data() {
        let mut t = test_terminal(10, 3);
        feed_str(
            &mut t,
            "\x1b]7501;state=idle:app=secret\x1b\\\x1b]7501;?\x1b\\",
        );
        assert_eq!(t.take_response(), crate::progstatus::QUERY_REPLY);
    }

    #[test]
    fn oversized_program_status_is_dropped_without_copying() {
        let mut payload = b"state=idle:x=".to_vec();
        payload.resize(1 << 20, b'a');
        let params: [&[u8]; 2] = [b"7501", &payload];
        let mut t = test_terminal(10, 3);
        let (calls, _, bytes) = crate::perf_bench::allocation_counts(|| {
            vte::Perform::osc_dispatch(&mut t, &params, false);
        });
        assert_eq!(t.status().len(), 0);
        assert!(calls < 20 && bytes < 4096, "must not copy a megabyte");
    }

    #[test]
    fn job_end_ris_and_replay_clear_status_records() {
        use crate::progstatus::State;
        let mut t = test_terminal(10, 3);
        feed_str(
            &mut t,
            "\x1b]7501;state=working:id=a\x1b\\\x1b]7501;state=done:id=b\x1b\\",
        );
        assert!(t.end_job());
        assert_eq!(t.status().state("a"), None);
        assert_eq!(t.status().state("b"), Some(State::Done));
        assert!(t.acknowledge_status());
        feed_str(&mut t, "\x1b]7501;state=idle\x1b\\\x1bc");
        assert_eq!(t.status().len(), 0, "RIS removes every record");

        let mut restored = test_terminal(10, 3);
        let dump = b"\x1b]7501;state=error\x1b\\\x07\x1b]7501;?\x1b\\".to_vec();
        restored.replay(dump.as_slice()).unwrap();
        assert_eq!(restored.status().len(), 0);
        assert!(!restored.take_attention());
        assert!(restored.take_response().is_empty());
    }

    #[test]
    fn bell_and_notifications_raise_attention_but_progress_does_not() {
        let mut t = test_terminal(10, 3);
        feed_str(&mut t, "a\x07b");
        assert!(t.take_attention(), "BEL");
        feed_str(&mut t, "\x1b]2;title\x07");
        assert!(!t.take_attention(), "a BEL-terminated OSC is not a bell");
        feed_str(&mut t, "\x1b]9;4;1;50\x1b\\\x1b]9;9;/tmp\x1b\\");
        assert!(!t.take_attention(), "ConEmu progress / cwd");
        feed_str(&mut t, "\x1b]9;Build finished\x1b\\");
        assert!(t.take_attention(), "iTerm2 OSC 9");
        feed_str(&mut t, "\x1b]777;preexec\x1b\\");
        assert!(!t.take_attention());
        feed_str(&mut t, "\x1b]777;notify;Title;Body\x1b\\");
        assert!(t.take_attention(), "OSC 777 notify");
    }

    #[test]
    fn title_version_counts_reports_and_resets() {
        let mut t = test_terminal(10, 3);
        assert_eq!(t.title_version(), 0);
        feed_str(&mut t, "\x1b]2;OC | fix\x1b\\");
        assert_eq!(t.title_version(), 1);
        feed_str(&mut t, "\x1b]0;same\x07\x1b]2;same\x07");
        assert_eq!(t.title_version(), 3);
        feed_str(&mut t, "\x1bc");
        assert_eq!(t.title_version(), 4);
        assert_eq!(t.title(), "");
    }

    /// Reference dispatcher retains the old append-aware grid write after
    /// Terminal's own continuation check. Compare against the new single
    /// decision/fresh-write path, including wrap-driven cursor changes.
    struct Reference<'a>(&'a mut Terminal);

    impl vte::Perform for Reference<'_> {
        fn print(&mut self, c: char) {
            let t = &mut self.0;
            if !t.grid.auto_wrap() {
                t.pending_wrap = false;
            }
            if t.pending_wrap {
                let cur = t.grid.cursor();
                if t.grid.append_to_cell(cur.x, cur.y, c) {
                    return;
                }
                t.grid.newline();
                t.pending_wrap = false;
            }
            if t.grid.append_to_prev(c) {
                return;
            }
            if c != '\0' && !crate::grid::unicode::is_joining_modifier(c) {
                t.last_graphic = Some(c);
            }
            t.grid.handle_wrap_if_needed();
            t.grid.put_char(c);
            if t.grid.auto_wrap() && t.grid.cursor().x >= t.grid.cols() {
                t.pending_wrap = true;
                let y = t.grid.cursor().y;
                t.grid.set_cursor(t.grid.cols().saturating_sub(1), y);
            } else if !t.grid.auto_wrap() {
                t.pending_wrap = false;
            }
        }
        fn execute(&mut self, byte: u8) {
            self.0.execute(byte);
        }
        fn csi_dispatch(
            &mut self,
            params: &Params,
            intermediates: &[u8],
            ignore: bool,
            action: char,
        ) {
            self.0.csi_dispatch(params, intermediates, ignore, action);
        }
        fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
            self.0.esc_dispatch(intermediates, ignore, byte);
        }
        fn osc_dispatch(&mut self, params: &[&[u8]], bell_terminated: bool) {
            self.0.osc_dispatch(params, bell_terminated);
        }
    }

    fn assert_same_terminal(actual: &Terminal, expected: &Terminal) {
        assert_eq!(actual.grid.cursor(), expected.grid.cursor());
        assert_eq!(actual.grid.pen(), expected.grid.pen());
        assert_eq!(actual.grid.total_lines(), expected.grid.total_lines());
        for line in 0..expected.grid.total_lines() {
            assert_eq!(
                actual.grid.global_line(line),
                expected.grid.global_line(line)
            );
        }
        assert_eq!(actual.grid.scroll_region(), expected.grid.scroll_region());
        assert_eq!(actual.grid.cursor_style(), expected.grid.cursor_style());
        assert_eq!(actual.grid.version, expected.grid.version);
        assert_eq!(actual.grid.content_version, expected.grid.content_version);
        assert_eq!(actual.pending_wrap, expected.pending_wrap);
        assert_eq!(actual.last_graphic, expected.last_graphic);
        assert_eq!(actual.pending_response, expected.pending_response);
        assert_eq!(actual.pending_clipboard, expected.pending_clipboard);
        assert_eq!(actual.title, expected.title);
        assert_eq!(actual.cwd, expected.cwd);
    }

    #[test]
    fn mixed_unicode_and_controls_match_reference_at_every_byte_split() {
        let corpora = [
            "abcdefghijk\r\nxyz\t!\x08?",
            "abce\u{301}\u{301}X 中\u{301}Y\r\n \u{301}Z",
            "\u{600}ab\u{600}cde\r\n\u{600}xyz",
            "👨\u{200d}👩\u{200d}👧 🇺🇸🇨🇦 #\u{fe0f}\u{20e3}👍🏽xyz",
            "abcd\x1b[2D\x1b[4h中\u{301}Z\x1b[4l\x1b[?7labcdef\x1b[?7hX",
            "top\r\nmain\x1b[?1049h中abc\u{301}\x1b[2Jx\x1b[?1049lZ\x1b[2;3r\x1b[3;1Hx\r\ny",
            "\x1b]2;a;b\x07\x1b]7;file:///tmp/a%20b\x1b\\\x1b]8;;https://a/b;c\x07中e\u{301}\x1b]8;;\x07X\x1b]52;c;aGk=\x1b\\\x1b[6n",
        ];
        for cols in [1, 2, 5, 9] {
            for corpus in corpora {
                let bytes = corpus.as_bytes();
                let mut reference = test_terminal(cols, 3);
                let mut parser = vte::Parser::new();
                parser.advance(&mut Reference(&mut reference), bytes);
                for split in 0..=bytes.len() {
                    let mut actual = test_terminal(cols, 3);
                    actual.feed(&bytes[..split]);
                    actual.feed(&bytes[split..]);
                    assert_same_terminal(&actual, &reference);
                }
                let mut bytewise = test_terminal(cols, 3);
                for byte in bytes {
                    bytewise.feed(std::slice::from_ref(byte));
                }
                assert_same_terminal(&bytewise, &reference);
            }
        }
    }

    #[test]
    fn prints_simple_text() {
        let mut t = test_terminal(10, 5);
        feed_str(&mut t, "hi");
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, 'h');
        assert_eq!(t.grid().cell(1, 0).unwrap().ch, 'i');
    }

    #[test]
    fn apply_config_updates_theme_and_truncates_title() {
        let mut t = test_terminal(10, 5);
        feed_str(&mut t, "\x1b]0;hello\x07");
        assert_eq!(t.title(), "hello");
        let mut cfg = crate::config::Config::default();
        cfg.theme.name = "vscode".to_string();
        cfg.terminal.max_title_chars = 3;
        t.apply_config(Theme::vscode(), &cfg);
        assert_eq!(t.theme(), Theme::vscode());
        assert_eq!(t.title(), "hel");
    }

    #[test]
    fn handles_crlf() {
        let mut t = test_terminal(10, 5);
        feed_str(&mut t, "a\r\nb");
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, 'a');
        assert_eq!(t.grid().cell(0, 1).unwrap().ch, 'b');
    }

    #[test]
    fn handles_sgr_color() {
        let mut t = test_terminal(10, 5);
        feed_str(&mut t, "\x1b[31mR\x1b[0mN");
        let r = t.grid().cell(0, 0).unwrap();
        let n = t.grid().cell(1, 0).unwrap();
        let theme = t.theme();
        assert_eq!(r.ch, 'R');
        assert_eq!(r.fg, crate::theme::Color::Indexed(1));
        assert_eq!(r.effective_fg(&theme), theme.ansi(1));
        assert_eq!(n.ch, 'N');
        assert_eq!(n.fg, crate::theme::Color::Default);
        assert_eq!(n.effective_fg(&theme), theme.foreground);
    }

    #[test]
    fn handles_cup_and_ed() {
        let mut t = test_terminal(10, 5);
        feed_str(&mut t, "hello");
        feed_str(&mut t, "\x1b[1;1H");
        assert_eq!(t.grid().cursor().x, 0);
        feed_str(&mut t, "\x1b[2J");
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, ' ');
    }

    #[test]
    fn handles_wrap() {
        let mut t = test_terminal(3, 2);
        feed_str(&mut t, "abcd");
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, 'a');
        assert_eq!(t.grid().cell(2, 0).unwrap().ch, 'c');
        assert_eq!(t.grid().cell(0, 1).unwrap().ch, 'd');
    }

    #[test]
    fn handles_truecolor() {
        let mut t = test_terminal(10, 2);
        feed_str(&mut t, "\x1b[38;2;10;20;30mX");
        let c = t.grid().cell(0, 0).unwrap();
        assert_eq!(
            c.fg,
            crate::theme::Color::Rgb(crate::theme::Rgb::new(10, 20, 30))
        );
    }

    #[test]
    fn ed1_and_el_modes_clear() {
        let mut t = test_terminal(4, 2);
        feed_str(&mut t, "abcd\r\nwxyz\x1b[1;3H");
        feed_str(&mut t, "\x1b[1K");
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, ' ');
        assert_eq!(t.grid().cell(2, 0).unwrap().ch, ' ');
        assert_eq!(t.grid().cell(3, 0).unwrap().ch, 'd');
        feed_str(&mut t, "\x1b[1J");
        assert_eq!(t.grid().cell(3, 0).unwrap().ch, 'd');
        assert_eq!(t.grid().cell(0, 1).unwrap().ch, 'w');
    }

    #[test]
    fn malformed_extended_sgr_is_ignored() {
        let mut t = test_terminal(5, 2);
        let before = t.grid().pen();
        // Truncated tails must not panic or change the pen.
        // (Note: leftover values that ARE real codes, e.g. the `1` in
        // `38;2;1`, still apply as usual — only the truncated prefix is skipped.)
        feed_str(&mut t, "\x1b[38;5mX\x1b[38;2;10mY\x1b[48mZ");
        assert_eq!(t.grid().pen(), before);
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, 'X');
    }

    #[test]
    fn full_sgr_attrs_set_and_reset() {
        use crate::grid::UnderlineStyle;
        let mut t = test_terminal(5, 2);
        feed_str(&mut t, "\x1b[1;2;3;7;9;53m");
        let pen = t.grid().pen();
        assert!(pen.bold && pen.dim && pen.italic);
        assert!(pen.inverse && pen.strikethrough && pen.overline);
        // 21 clears bold only (vte CancelBold); 22 clears bold+dim.
        feed_str(&mut t, "\x1b[21m");
        assert!(!t.grid().pen().bold);
        assert!(t.grid().pen().dim);
        feed_str(&mut t, "\x1b[1;2m\x1b[22m");
        assert!(!t.grid().pen().bold);
        assert!(!t.grid().pen().dim);
        feed_str(&mut t, "\x1b[23;27;29;55m");
        let pen = t.grid().pen();
        assert!(!pen.italic && !pen.inverse && !pen.strikethrough && !pen.overline);
        // Underline single via `4`, cleared by `24` (color persists).
        feed_str(&mut t, "\x1b[58;2;1;2;3m\x1b[4m");
        assert_eq!(t.grid().pen().underline, UnderlineStyle::Single);
        feed_str(&mut t, "\x1b[24m");
        assert_eq!(t.grid().pen().underline, UnderlineStyle::None);
        assert!(t.grid().pen().underline_color.is_some());
        feed_str(&mut t, "\x1b[59m");
        assert!(t.grid().pen().underline_color.is_none());
        // Full reset clears everything.
        feed_str(&mut t, "\x1b[1;2;3;7;9;53m\x1b[58;5;200m\x1b[0m");
        assert_eq!(t.grid().pen(), t.grid().pen().clone());
        let pen = t.grid().pen();
        assert!(!pen.bold && !pen.dim && !pen.italic);
        assert!(!pen.inverse && !pen.strikethrough && !pen.overline);
        assert_eq!(pen.underline, UnderlineStyle::None);
        assert!(pen.underline_color.is_none());
    }

    #[test]
    fn underline_styles_colon_vs_semicolon() {
        use crate::grid::UnderlineStyle;
        let mut t = test_terminal(5, 2);
        for (seq, style) in [
            ("\x1b[4:0m", UnderlineStyle::None),
            ("\x1b[4:1m", UnderlineStyle::Single),
            ("\x1b[4:2m", UnderlineStyle::Double),
            ("\x1b[4:3m", UnderlineStyle::Curly),
            ("\x1b[4:4m", UnderlineStyle::Dotted),
            ("\x1b[4:5m", UnderlineStyle::Dashed),
            ("\x1b[4m", UnderlineStyle::Single),
        ] {
            feed_str(&mut t, "\x1b[0m");
            feed_str(&mut t, seq);
            assert_eq!(t.grid().pen().underline, style, "seq={seq:?}");
        }
        // `4;3` is two codes (underline + italic), not curly.
        feed_str(&mut t, "\x1b[0m\x1b[4;3m");
        assert_eq!(t.grid().pen().underline, UnderlineStyle::Single);
        assert!(t.grid().pen().italic);
    }

    #[test]
    fn extended_colon_colors_and_colorspace() {
        use crate::theme::{Color, Rgb};
        let mut t = test_terminal(5, 2);
        feed_str(&mut t, "\x1b[38:5:200m");
        assert_eq!(t.grid().pen().fg, Color::Indexed(200));
        assert_eq!(
            t.grid().pen().fg.resolve_fg(&t.theme()),
            t.grid().extended_palette(200)
        );
        feed_str(&mut t, "\x1b[0m\x1b[38:2:10:20:30m");
        assert_eq!(t.grid().pen().fg, Color::Rgb(Rgb::new(10, 20, 30)));
        feed_str(&mut t, "\x1b[0m\x1b[48:2:40:50:60m");
        assert_eq!(t.grid().pen().bg, Color::Rgb(Rgb::new(40, 50, 60)));
        // Colorspace id skipped: `38:2:<cs>:r:g:b`.
        feed_str(&mut t, "\x1b[0m\x1b[38:2:0:11:22:33m");
        assert_eq!(t.grid().pen().fg, Color::Rgb(Rgb::new(11, 22, 33)));
        // Underline color both forms + reset.
        feed_str(&mut t, "\x1b[58:2:1:2:3m");
        assert_eq!(
            t.grid().pen().underline_color,
            Some(Color::Rgb(Rgb::new(1, 2, 3)))
        );
        feed_str(&mut t, "\x1b[59m");
        assert!(t.grid().pen().underline_color.is_none());
        feed_str(&mut t, "\x1b[58;5;124m");
        assert_eq!(t.grid().pen().underline_color, Some(Color::Indexed(124)));
    }

    #[test]
    fn inverse_and_dim_affect_effective_colors() {
        let mut t = test_terminal(5, 2);
        let theme = t.theme();
        feed_str(&mut t, "\x1b[31m\x1b[44m");
        let fg = t.grid().pen().fg.resolve_fg(&theme);
        let bg = t.grid().pen().bg.resolve_bg(&theme);
        feed_str(&mut t, "A");
        let plain = t.grid().cell(0, 0).unwrap();
        assert_eq!(plain.effective_fg(&theme), fg);
        assert_eq!(plain.effective_bg(&theme), bg);
        feed_str(&mut t, "\x1b[7mB");
        let inv = t.grid().cell(1, 0).unwrap();
        assert!(inv.inverse);
        assert_eq!(inv.effective_fg(&theme), bg);
        assert_eq!(inv.effective_bg(&theme), fg);
        feed_str(&mut t, "\x1b[27m\x1b[2mC");
        let dim = t.grid().cell(2, 0).unwrap();
        assert!(dim.dim);
        assert_eq!(dim.effective_fg(&theme), fg.dimmed());
    }

    #[test]
    fn erase_clears_full_sgr_attrs() {
        let mut t = test_terminal(4, 2);
        feed_str(&mut t, "\x1b[1;2;3;7;9;53m\x1b[4:3m\x1b[58;5;200m");
        feed_str(&mut t, "\x1b[2J");
        let c = t.grid().cell(0, 0).unwrap();
        assert!(!c.bold && !c.dim && !c.italic);
        assert!(!c.inverse && !c.strikethrough && !c.overline);
        assert_eq!(c.underline, crate::grid::UnderlineStyle::None);
        assert!(c.underline_color.is_none());
    }

    #[test]
    fn osc_title_is_stored_for_tab_labels() {
        let mut t = test_terminal(10, 2);
        assert_eq!(t.title(), "");
        feed_str(&mut t, "\x1b]0;nvim | ~/dev\x07");
        assert_eq!(t.title(), "nvim | ~/dev");
        // Icon title (1) and window title (2) also update.
        feed_str(&mut t, "\x1b]2;second\x07");
        assert_eq!(t.title(), "second");
        // Titles containing ';' survive vte's param splitting.
        feed_str(&mut t, "\x1b]0;a;b\x07");
        assert_eq!(t.title(), "a;b");
    }

    #[test]
    fn osc_non_title_is_ignored() {
        let mut t = test_terminal(10, 2);
        feed_str(&mut t, "\x1b]0;kept\x07");
        // OSC 4 (palette) must not clobber the title.
        feed_str(&mut t, "\x1b]4;1;red\x07");
        assert_eq!(t.title(), "kept");
    }

    #[test]
    fn osc_cwd_is_stored_for_labels() {
        let mut t = test_terminal(10, 2);
        assert_eq!(t.cwd(), None);
        assert_eq!(t.cwd_version(), 0);
        feed_str(&mut t, "\x1b]7;file://localhost/Users/x/dev\x07");
        assert_eq!(t.cwd(), Some("/Users/x/dev"));
        assert_eq!(t.cwd_version(), 1);
        // A bare OSC 7 keeps the last directory instead of clearing it.
        feed_str(&mut t, "\x1b]7\x07");
        assert_eq!(t.cwd(), Some("/Users/x/dev"));
        assert_eq!(t.cwd_version(), 1);
        // Full reset (ESC c) drops it along with the title; the version
        // stays monotonic so a later report still counts as fresh.
        feed_str(&mut t, "\x1bc");
        assert_eq!(t.cwd(), None);
        assert_eq!(t.cwd_host(), &CwdHost::Empty);
        assert_eq!(t.cwd_version(), 1);
        assert_eq!(t.title(), "");

        // Authority host is tracked so local path resolution can distinguish
        // local shells from remote SSH hosts.
        feed_str(&mut t, "\x1b]7;file:///tmp\x07");
        assert_eq!(t.cwd_host(), &CwdHost::Empty);
        assert!(t.cwd_host().is_local(Some("mac.local")));
        feed_str(&mut t, "\x1b]7;file://remote.example/var/log\x07");
        assert_eq!(t.cwd_host(), &CwdHost::Named("remote.example".into()));
        assert!(!t.cwd_host().is_local(Some("mac.local")));
        feed_str(&mut t, "\x1b]7;file://mac/Users/x\x07");
        assert!(t.cwd_host().is_local(Some("mac.local")));
    }

    #[test]
    fn osc8_hyperlink_applies_to_printed_cells() {
        let mut t = test_terminal(20, 2);
        feed_str(&mut t, "\x1b]8;;https://example.com\x07cli\x1b]8;;\x07ck");
        let row = t.grid().global_line(0).unwrap();
        let id = row.get(0).unwrap().hyperlink.expect("c is linked");
        assert_eq!(t.grid().hyperlink_uri(id), Some("https://example.com"));
        assert_eq!(row.get(1).unwrap().hyperlink, Some(id));
        assert_eq!(row.get(2).unwrap().hyperlink, Some(id));
        assert_eq!(
            row.get(3).unwrap().hyperlink,
            None,
            "empty URI ends the link"
        );
        // `id=` params are accepted and ignored; BEL or ST both work.
        feed_str(&mut t, "\x1b]8;id=42;https://a.b\x1b\\x");
        let row = t.grid().global_line(0).unwrap();
        assert!(row.get(5).unwrap().hyperlink.is_some());
        // SGR does not clear an active hyperlink (spec behavior).
        feed_str(&mut t, "\x1b]8;;https://c.d\x07\x1b[0my");
        let row = t.grid().global_line(0).unwrap();
        assert!(
            row.get(6).unwrap().hyperlink.is_some(),
            "SGR 0 keeps the link open"
        );
        // Full reset (ESC c) drops the link state and clears cells.
        feed_str(&mut t, "\x1bc");
        feed_str(&mut t, "z");
        let row = t.grid().global_line(0).unwrap();
        assert_eq!(row.get(0).unwrap().hyperlink, None);
    }

    #[test]
    fn osc8_hyperlink_shows_in_hint_view() {
        let mut t = test_terminal(24, 2);
        feed_str(
            &mut t,
            "\x1b]8;;https://example.com\x07link\x1b]8;;\x07 plain https://a.b",
        );
        let view = crate::links::HintView::build(t.grid(), true);
        // OSC 8 run (cols 0..3) and the detected URL (cols 11..21).
        assert_eq!(view.rows[0], vec![(0, 3), (11, 21)]);
        assert!(view.hit(0, 2, 1));
        assert!(!view.hit(0, 4, 1));
        // `detect_urls = false` keeps only the OSC 8 run.
        let view = crate::links::HintView::build(t.grid(), false);
        assert_eq!(view.rows[0], vec![(0, 3)]);
    }

    #[test]
    fn soft_wrap_flags_track_decawm_wide_pad_edits_and_regions() {
        use crate::grid::RowWrap;

        // Exact width + CRLF stays None; overflowing sets Soft.
        let mut t = test_terminal(5, 3);
        feed_str(&mut t, "12345\r\n");
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::None);
        feed_str(&mut t, "abcdef\r\n");
        assert_eq!(t.grid().global_line(1).unwrap().wrap(), RowWrap::Soft);
        assert_eq!(t.grid().global_line(2).unwrap().wrap(), RowWrap::None);

        // Wide char at last column pads and sets WidePad.
        let mut t = test_terminal(5, 2);
        feed_str(&mut t, "abcd中x");
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::WidePad);
        assert_eq!(t.grid().global_line(1).unwrap().wrap(), RowWrap::None);

        // Overwriting the right edge clears stale wrap until another char wraps.
        feed_str(&mut t, "\x1b[1;5HZ");
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::None);

        // EL / ED / ICH / DCH / ECH clear affected wrap flags.
        let mut t = test_terminal(4, 3);
        feed_str(&mut t, "abcdefgh");
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::Soft);
        feed_str(&mut t, "\x1b[1;2H\x1b[K"); // EL 0 on row 0
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::None);

        feed_str(&mut t, "\x1b[2J\x1b[Habcdefgh");
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::Soft);
        feed_str(&mut t, "\x1b[1;2H\x1b[1@"); // ICH on row 0
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::None);

        feed_str(&mut t, "\x1b[2J\x1b[Habcdefgh");
        feed_str(&mut t, "\x1b[1;2H\x1b[1P"); // DCH on row 0
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::None);

        feed_str(&mut t, "\x1b[2J\x1b[Habcdefgh");
        feed_str(&mut t, "\x1b[1;4H\x1b[1X"); // ECH covering right edge
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::None);

        // 1-row terminal wrapping archives the Soft flag into scrollback.
        let mut t = test_terminal(4, 1);
        feed_str(&mut t, "abcdef");
        assert_eq!(t.grid().scrollback_len(), 1);
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::Soft);
        assert_eq!(t.grid().global_line(1).unwrap().wrap(), RowWrap::None);

        // Partial scroll region: wrapping at region bottom keeps Soft on the
        // scrolled row, and outside-margins bottom row does not set wrap.
        let mut t = test_terminal(4, 4);
        feed_str(&mut t, "\x1b[2;3r\x1b[3;1Habcdef");
        assert_eq!(t.grid().global_line(1).unwrap().wrap(), RowWrap::Soft);
        assert_eq!(t.grid().global_line(2).unwrap().wrap(), RowWrap::None);
        feed_str(&mut t, "\x1b[4;1Habcdef");
        assert_eq!(
            t.grid().global_line(3).unwrap().wrap(),
            RowWrap::None,
            "bottom row outside scroll margins cannot advance"
        );
    }

    #[test]
    fn osc52_set_decode_and_queue() {
        let mut t = test_terminal(10, 2);
        // "hi" -> aGk=
        feed_str(&mut t, "\x1b]52;c;aGk=\x07");
        assert_eq!(t.take_clipboard(), vec![ClipboardOp::Set("hi".to_string())]);
        // Whitespace/newlines inside the payload are tolerated (tmux).
        feed_str(&mut t, "\x1b]52;c;YW\n\tI=\x07");
        assert_eq!(t.take_clipboard(), vec![ClipboardOp::Set("ab".to_string())]);
        // Unknown targets are ignored; an empty payload clears the clipboard.
        feed_str(&mut t, "\x1b]52;z;YQ==\x07");
        feed_str(&mut t, "\x1b]52;c;\x07");
        assert_eq!(t.take_clipboard(), vec![ClipboardOp::Set(String::new())]);
        // Invalid base64 is dropped.
        feed_str(&mut t, "\x1b]52;c;!!!not-base64!!!\x07");
        assert!(t.take_clipboard().is_empty());
    }

    #[test]
    fn osc52_query_and_reply_roundtrip() {
        let mut t = test_terminal(10, 2);
        feed_str(&mut t, "\x1b]52;c;?\x07");
        assert_eq!(t.take_clipboard(), vec![ClipboardOp::Query]);
        let reply = osc52_reply("hi");
        assert_eq!(reply, b"\x1b]52;c;aGk=\x1b\\".to_vec());
    }

    #[test]
    fn osc52_oversized_payload_is_dropped() {
        let mut t = test_terminal(10, 2);
        // 4/3 bytes encoded per input byte: exceed the cap without decoding.
        let encoded = "A".repeat(MAX_CLIPBOARD_BYTES / 3 * 4 + 8);
        feed_str(&mut t, &format!("\x1b]52;c;{encoded}\x07"));
        assert!(t.take_clipboard().is_empty());
    }

    #[test]
    fn sgr_underline_is_stored_on_cells() {
        use crate::grid::{CursorShape, CursorStyle, UnderlineStyle};
        let mut t = test_terminal(5, 2);
        feed_str(&mut t, "\x1b[4mU\x1b[24mN");
        assert_eq!(
            t.grid().cell(0, 0).unwrap().underline,
            UnderlineStyle::Single
        );
        assert_eq!(t.grid().cell(1, 0).unwrap().underline, UnderlineStyle::None);
        // Default cursor style is blinking block.
        assert_eq!(t.cursor_style(), CursorStyle::default());
        assert_eq!(
            t.cursor_style(),
            CursorStyle {
                shape: CursorShape::Block,
                blinking: true,
            }
        );
    }

    #[test]
    fn erase_uses_pen_bg_and_reset_clears_to_default() {
        let mut t = test_terminal(4, 2);
        feed_str(&mut t, "\x1b[41m\x1b[2J");
        let c = t.grid().cell(0, 0).unwrap();
        assert_eq!(c.bg, crate::theme::Color::Indexed(1));
        assert_eq!(c.fg, crate::theme::Color::Default);
        // Full reset clears pen first, so BCE fill lands on default bg.
        feed_str(&mut t, "\x1bc");
        let c = t.grid().cell(0, 0).unwrap();
        assert_eq!(c.bg, crate::theme::Color::Default);
    }

    #[test]
    fn wide_emoji_feed_occupies_two_cols() {
        let mut t = test_terminal(6, 2);
        feed_str(&mut t, "😀");
        let lead = t.grid().cell(0, 0).unwrap();
        assert_eq!(lead.width, 2);
        assert_eq!(lead.ch, '😀');
        assert_eq!(t.grid().cell(1, 0).unwrap().width, 0);
    }

    #[test]
    fn combining_feed_attaches_without_wrap() {
        let mut t = test_terminal(3, 2);
        feed_str(&mut t, "abc");
        // Pending wrap is set (cursor past margin, clamped to last col).
        feed_str(&mut t, "\u{0301}");
        // Combining attaches to `c`, no newline.
        assert_eq!(t.grid().cell(2, 0).unwrap().cluster(), "c\u{0301}");
        assert_eq!(t.grid().cell(0, 1).unwrap().ch, ' ');
    }

    #[test]
    fn zwj_feed_stays_in_one_cell() {
        let mut t = test_terminal(8, 2);
        feed_str(&mut t, "👨\u{200D}👩\u{200D}👧");
        let lead = t.grid().cell(0, 0).unwrap();
        assert_eq!(lead.width, 2);
        assert_eq!(lead.cluster(), "👨\u{200D}👩\u{200D}👧");
    }

    /// Full observable state after a feed: cells plus the side channels
    /// (`take_*` drain, so each snapshot owns its copy).
    #[derive(Debug, PartialEq)]
    struct FeedSnapshot {
        cells: Vec<Vec<crate::grid::Cell>>,
        title: String,
        cwd: Option<String>,
        clipboard: Vec<ClipboardOp>,
        response: Vec<u8>,
    }

    fn snapshot_after(t: &mut Terminal) -> FeedSnapshot {
        let cells = (0..t.rows())
            .map(|y| {
                (0..t.cols())
                    .map(|x| t.grid().cell(x, y).unwrap())
                    .collect()
            })
            .collect();
        FeedSnapshot {
            cells,
            title: t.title().to_string(),
            cwd: t.cwd().map(|s| s.to_string()),
            clipboard: t.take_clipboard(),
            response: t.take_response(),
        }
    }

    #[test]
    fn split_feeds_match_whole_feeds_at_every_offset() {
        // The 8KB PTY read boundary can cut an escape sequence anywhere:
        // every split point must render exactly like the one-shot feed.
        // Covers CSI, SGR truecolor, OSC title/cwd/hyperlink/clipboard,
        // ESC singles, alt-screen, and multibyte UTF-8 cut mid-char.
        let cases: &[&[u8]] = &[
            b"\x1b[2;3H",
            b"\x1b[38;2;10;20;30mX",
            b"\x1b]0;nvim | ~/dev\x07",
            b"\x1b]7;file://localhost/Users/x/dev\x07",
            b"\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\",
            b"\x1b]52;c;aGk=\x07",
            b"\x1bM\x1b7ab\x1b8",
            b"\x1b[?1049hX\x1b[?1049l",
            b"\x1b[1;31mhi\x1b]0;ti;tle\x07\x1b[0m",
            "é中\x1b[31m✓ok".as_bytes(),
        ];
        for seq in cases {
            let mut reference = test_terminal(10, 5);
            reference.feed(seq);
            let reference = snapshot_after(&mut reference);
            for split in 1..seq.len() {
                let mut t = test_terminal(10, 5);
                t.feed(&seq[..split]);
                t.feed(&seq[split..]);
                assert_eq!(
                    snapshot_after(&mut t),
                    reference,
                    "seq={seq:?} split={split}"
                );
            }
        }
    }

    #[test]
    fn byte_at_a_time_feed_matches() {
        // Degenerate chunking: one byte per `feed` must still converge.
        let seq = b"\x1b[1;31mhi\x1b]0;title\x07\x1b[0m\x1b[2;3H";
        let mut reference = test_terminal(10, 5);
        reference.feed(seq);
        let reference = snapshot_after(&mut reference);
        let mut t = test_terminal(10, 5);
        for b in seq.iter() {
            t.feed(std::slice::from_ref(b));
        }
        assert_eq!(snapshot_after(&mut t), reference);
    }

    #[test]
    fn theme_switch_updates_existing_cells_pens_alt_and_scrollback_preserving_truecolor() {
        use crate::theme::Rgb;

        let initial = Theme::tokyo_night();
        let next = Theme::vscode();
        let mut t = Terminal::new(16, 4, initial);

        // Archive rows into scrollback (including default, ANSI, 256-color,
        // and truecolor) and push enough lines to seal a compact chunk.
        for _ in 0..40 {
            feed_str(
                &mut t,
                "D\x1b[31mR\x1b[44mB\x1b[38;5;196mX\x1b[38;2;10;20;30mT\x1b[0m\r\n",
            );
        }
        // Main-screen row with default, ANSI fg/bg/underline, inverse, dim,
        // 256-color, and truecolor; leave trailing default blanks.
        feed_str(
            &mut t,
            "P\x1b[31;44mA\x1b[0;4;58:5:2mU\x1b[0;7mI\x1b[0;2;31mM\x1b[0;38;2;1;2;3;48;2;4;5;6;58:2:7:8:9mC\x1b[0m",
        );
        // Save pen carrying ANSI green fg and default bg, then enter alt screen.
        feed_str(&mut t, "\x1b[32m\x1b7\x1b[?1049h\x1b[0mH\x1b[34mB\x1b[0m");
        assert!(t.is_alt());

        // Switch theme on the already-open terminal.
        t.set_theme(next);
        assert_eq!(t.theme(), next);

        // Alt screen: existing default text, ANSI text, and blank cells follow `next`.
        let alt_h = t.grid().cell(0, 0).unwrap();
        let alt_b = t.grid().cell(1, 0).unwrap();
        let alt_blank = t.grid().cell(10, 2).unwrap();
        assert_eq!(alt_h.effective_fg(&next), next.foreground);
        assert_eq!(alt_h.effective_bg(&next), next.background);
        assert_eq!(alt_b.effective_fg(&next), next.ansi(4));
        assert_eq!(alt_blank.effective_bg(&next), next.background);

        // New writes and BCE clear immediately use `next` without any SGR reset.
        feed_str(&mut t, "N\x1b[2J");
        let cleared = t.grid().cell(0, 0).unwrap();
        assert_eq!(cleared.effective_bg(&next), next.background);
        assert_eq!(cleared.effective_fg(&next), next.foreground);

        // Exit alt screen and restore saved pen: saved main cells and saved pen
        // also follow `next`, while truecolor stays untouched.
        feed_str(&mut t, "\x1b[?1049l\x1b8G");
        let main_row = t.grid().cursor().y;
        let plain = t.grid().cell(0, main_row).unwrap();
        let ansi = t.grid().cell(1, main_row).unwrap();
        let ul = t.grid().cell(2, main_row).unwrap();
        let inv = t.grid().cell(3, main_row).unwrap();
        let dim = t.grid().cell(4, main_row).unwrap();
        let tc = t.grid().cell(5, main_row).unwrap();
        let saved_pen_char = t.grid().cell(6, main_row).unwrap();
        let main_blank = t.grid().cell(12, main_row).unwrap();

        assert_eq!(plain.effective_fg(&next), next.foreground);
        assert_eq!(plain.effective_bg(&next), next.background);
        assert_eq!(ansi.effective_fg(&next), next.ansi(1));
        assert_eq!(ansi.effective_bg(&next), next.ansi(4));
        assert_eq!(ul.underline_color.unwrap().resolve_fg(&next), next.ansi(2));
        assert_eq!(inv.effective_fg(&next), next.background);
        assert_eq!(inv.effective_bg(&next), next.foreground);
        assert_eq!(dim.effective_fg(&next), next.ansi(1).dimmed());
        assert_eq!(tc.effective_fg(&next), Rgb::new(1, 2, 3));
        assert_eq!(tc.effective_bg(&next), Rgb::new(4, 5, 6));
        assert_eq!(
            tc.underline_color.unwrap().resolve_fg(&next),
            Rgb::new(7, 8, 9)
        );
        assert_eq!(saved_pen_char.effective_fg(&next), next.ansi(2));
        assert_eq!(saved_pen_char.effective_bg(&next), next.background);
        assert_eq!(main_blank.effective_bg(&next), next.background);

        // Scrollback rows resolve default and ANSI 0..16 under `next`, while
        // 256-color (196) and truecolor stay fixed.
        let sb = t.grid().global_line_cells(0).unwrap();
        assert_eq!(sb[0].effective_fg(&next), next.foreground);
        assert_eq!(sb[0].effective_bg(&next), next.background);
        assert_eq!(sb[1].effective_fg(&next), next.ansi(1));
        assert_eq!(sb[2].effective_bg(&next), next.ansi(4));
        assert_eq!(sb[3].effective_fg(&next), next.palette_color(196));
        assert_eq!(sb[4].effective_fg(&next), Rgb::new(10, 20, 30));
        assert_eq!(sb[10].effective_bg(&next), next.background);
    }

    #[test]
    fn clear_scrollback_clears_primary_history_and_ignores_alt_screen() {
        let mut t = Terminal::new(10, 2, Theme::default());
        assert!(!t.clear_scrollback(), "empty history is a no-op");
        feed_str(&mut t, "l1\r\nl2\r\nl3\r\nl4");
        assert_eq!(t.grid().scrollback_len(), 2);
        assert!(t.scroll_to_top());
        assert_eq!(t.scroll_offset(), 2);

        // Alt screen preserves main scrollback instead of wiping it.
        feed_str(&mut t, "\x1b[?1049h");
        assert!(t.is_alt());
        assert!(!t.clear_scrollback());
        feed_str(&mut t, "\x1b[?1049l");
        assert_eq!(t.grid().scrollback_len(), 2);

        let dropped_before = t.grid().history_dropped();
        assert!(t.clear_scrollback());
        assert_eq!(t.grid().scrollback_len(), 0);
        assert_eq!(t.scroll_offset(), 0);
        assert_eq!(t.grid().history_dropped(), dropped_before + 2);
        assert!(!t.clear_scrollback(), "second clear is a no-op");
    }

    #[test]
    fn osc133_marks_split_safe_and_expire_osc7501_records() {
        let mut t = Terminal::new(20, 4, Theme::default());
        let stream = concat!(
            "\x1b]133;A\x07$ \x1b]133;B\x07cmd1\r\n",
            "\x1b]133;C\x07\x1b]7501;state=working:id=s1\x1b\\line1\r\nline2\r\n",
            "\x1b]7501;state=done:id=s2\x1b\\",
            "\x1b]133;D;0\x07",
            "\x1b]133;A\x07$ \x1b]133;B\x07fail\r\n",
            "\x1b]133;C\x07boom\r\n",
            "\x1b]133;D;127\x07",
            "\x1b]133;A\x07$ \x1b]133;B\x07",
        );
        // Feed 1 byte at a time to verify arbitrary chunk splitting.
        for b in stream.as_bytes() {
            t.feed(std::slice::from_ref(b));
        }
        // OSC 133;D/A expired the `working` record while preserving unread `done`.
        assert_eq!(t.status().state("s1"), None);
        assert_eq!(t.status().state("s2"), Some(crate::progstatus::State::Done));
        assert_eq!(t.prompts().phase(), crate::prompt::PromptPhase::Input);
        assert_eq!(t.prompts().len(), 3);
        assert_eq!(
            t.prompts().marks()[0].status,
            crate::prompt::CommandStatus::Finished(Some(0))
        );
        assert_eq!(
            t.prompts().marks()[1].status,
            crate::prompt::CommandStatus::Finished(Some(127))
        );
        assert_eq!(
            t.prompts().marks()[2].status,
            crate::prompt::CommandStatus::Prompt
        );
        // Pure OSC 133 mark changes bump grid.version without invalidating
        // content_version (preserving search match caches).
        let ver_before = t.grid().version;
        let content_before = t.grid().content_version;
        feed_str(&mut t, "\x1b]133;C\x1b\\");
        assert_ne!(t.grid().version, ver_before);
        assert_eq!(t.grid().content_version, content_before);
    }

    #[test]
    fn osc133_isolated_from_alt_screen_and_cleared_on_ed2_resize_ris_and_replay() {
        let mut t = Terminal::new(10, 3, Theme::default());
        feed_str(
            &mut t,
            "\x1b]133;A\x07$ a\r\n\x1b]133;C\x07out1\r\n\x1b]133;D;0\x07\
             \x1b]133;A\x07$ b\r\n\x1b]133;C\x07out2\r\n\x1b]133;D;1\x07\
             \x1b]133;A\x07$ ",
        );
        assert_eq!(t.prompts().len(), 3);

        // Alt screen ignores incoming OSC 133 and preserves primary marks.
        feed_str(
            &mut t,
            "\x1b[?1049h\x1b]133;A\x07alt\x1b]133;C\x07\x1b]133;D;9\x07",
        );
        assert!(t.is_alt());
        assert_eq!(t.prompts().len(), 3);
        assert!(
            t.prompt_marks_view(crate::prompt::PromptIndicatorMode::All)
                .is_empty()
        );
        assert!(!t.can_jump_prev_prompt());
        assert!(t.target_command_output().is_none());
        feed_str(&mut t, "\x1b[?1049l");
        assert!(!t.is_alt());
        assert!(t.can_jump_prev_prompt());
        assert!(t.target_command_output().is_some());

        // `CSI 2 J` drops live-screen marks while keeping scrollback marks.
        let sb_marks = t
            .prompts()
            .marks()
            .iter()
            .filter(|m| {
                m.prompt_line < t.grid().history_dropped() + t.grid().scrollback_len() as u64
            })
            .count();
        feed_str(&mut t, "\x1b[2J");
        assert_eq!(t.prompts().len(), sb_marks);

        // `clear_scrollback` prunes scrollback marks.
        assert!(t.clear_scrollback());
        assert_eq!(t.prompts().len(), 0);

        // Exact-width output without trailing newline (`pending_wrap = true`)
        // retains the last column when `133;D` arrives.
        feed_str(
            &mut t,
            "\x1b[H\x1b]133;A\x07$ \r\n\x1b]133;C\x070123456789\x1b]133;D;0\x07",
        );
        let range = t.target_command_output().expect("output range");
        let extracted = crate::selection::extract_range(range.start, range.end, |g| {
            t.grid().global_line_cells(g).map(|row| {
                row.into_iter()
                    .map(|c| crate::selection::SelCell {
                        text: c.cluster(),
                        width: c.width,
                    })
                    .collect()
            })
        });
        assert_eq!(extracted, "0123456789");

        // Height shrink pushes the top prompt into scrollback non-destructively,
        // keeping both prompts alive and jumpable.
        feed_str(&mut t, "\r\n\x1b]133;A\x07bottom");
        assert_eq!(t.prompts().len(), 2);
        t.resize(10, 2);
        assert_eq!(t.prompts().len(), 2);
        assert!(t.can_jump_prev_prompt());

        // Width shrink reflows "0123456789" onto two visual rows and remaps the
        // second prompt and first command's output range accordingly; widening
        // back restores them.
        t.resize(5, 4);
        assert_eq!(t.prompts().len(), 2);
        let reflowed_range = t.target_command_output().expect("reflowed output range");
        assert_eq!(
            reflowed_range.end.y - reflowed_range.start.y,
            1,
            "10-char line wraps onto 2 visual rows at width 5"
        );
        t.resize(10, 4);
        let widened_range = t.target_command_output().expect("widened output range");
        assert_eq!(widened_range.start.y, widened_range.end.y);

        // RIS clears all prompt marks and resets phase to Unknown.
        feed_str(&mut t, "\x1bc");
        assert!(t.prompts().is_empty());
        assert_eq!(t.prompts().phase(), crate::prompt::PromptPhase::Unknown);
        assert!(!t.prompts().has_command_lifecycle());

        // Replay clears any OSC 133 embedded in a dump file.
        let dump = b"\x1b]133;A\x07$ hi\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07";
        t.replay(dump.as_slice()).unwrap();
        assert!(t.prompts().is_empty());
        assert_eq!(t.prompts().phase(), crate::prompt::PromptPhase::Unknown);
    }
}
