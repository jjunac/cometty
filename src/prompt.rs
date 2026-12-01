//! `OSC 133` shell integration (semantic prompt marks).
//!
//! Pure, toolkit-free model mirroring [`crate::progstatus`]: parses `OSC 133`
//! (`A` prompt start, `B` prompt end / command start, `C` command executed /
//! output start, `D` command finished + optional exit code) without copying
//! payloads, tracks bounded per-tab command blocks in monotonic line-stream
//! coordinates (`history_dropped + global_line`), and projects visible gutter
//! indicators, prompt-jump targets, and single-command output ranges.

use std::collections::VecDeque;

use crate::grid::Grid;
use crate::selection::{CellPos, Selection};

/// Maximum command marks retained per terminal (~320 KiB worst-case ceiling).
pub const MAX_MARKS: usize = 4_096;

/// Logical width of the left exit-status gutter when enabled.
pub const PROMPT_GUTTER_POINTS: f32 = 6.0;

/// Canonical config values for `[terminal] prompt_indicators` (single source of
/// truth for config parsing and Settings UI).
pub const PROMPT_INDICATOR_MODES: &[&str] = &["all", "errors", "off"];

/// Bounded scan budget for optional parameters after `133;A` / `133;D`.
const MAX_SCAN_FIELDS: usize = 32;
const MAX_SCAN_BYTES: usize = 4_096;

/// Which prompt exit-status indicators are painted in the left gutter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PromptIndicatorMode {
    /// Show succeeded (green), failed (red), and running (blue) commands.
    #[default]
    All,
    /// Show only failed (non-zero exit) commands; gutter stays reserved.
    Errors,
    /// Hide indicators and remove the left gutter (`0.0` width).
    Off,
}

impl PromptIndicatorMode {
    pub fn from_config(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "errors" => Self::Errors,
            "off" => Self::Off,
            _ => Self::All,
        }
    }

    /// Logical width reserved on the left edge of the terminal grid.
    pub fn gutter_points(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::All | Self::Errors => PROMPT_GUTTER_POINTS,
        }
    }

    /// Whether `status` paints a gutter bar under this mode.
    pub fn shows(self, status: CommandStatus) -> bool {
        match self {
            Self::Off => false,
            Self::Errors => matches!(status, CommandStatus::Finished(Some(code)) if code != 0),
            Self::All => matches!(
                status,
                CommandStatus::Running | CommandStatus::Finished(Some(_))
            ),
        }
    }
}

/// Prompt classification for `OSC 133 ; A`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    /// Primary prompt (`k=i` or `k` omitted).
    Primary,
    /// Continuation (`k=c`), secondary (`k=s`), or right (`k=r`) prompt.
    Secondary,
}

/// One parsed `OSC 133` semantic prompt event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Osc133 {
    PromptStart(PromptKind),
    PromptEnd,
    CommandStart,
    CommandEnd(Option<i32>),
}

/// Parse an `OSC 133` payload from its `;`-separated fields without allocating.
///
/// Unrecognized subcommands (`P`, `L`, `N`, …) return `None`. Optional trailing
/// parameters (`cmdline=...`, `aid=...`, …) are bounded and ignored rather than
/// retained.
pub fn parse<'a>(mut fields: impl Iterator<Item = &'a [u8]>) -> Option<Osc133> {
    let kind = fields.next()?;
    match kind {
        b"A" => {
            let mut prompt_kind = PromptKind::Primary;
            let mut scanned_bytes = 0usize;
            for field in fields.take(MAX_SCAN_FIELDS) {
                scanned_bytes = scanned_bytes.saturating_add(field.len());
                if scanned_bytes > MAX_SCAN_BYTES {
                    break;
                }
                if let Some(val) = field.strip_prefix(b"k=")
                    && !val.is_empty()
                {
                    prompt_kind = if val == b"i" {
                        PromptKind::Primary
                    } else {
                        PromptKind::Secondary
                    };
                }
            }
            Some(Osc133::PromptStart(prompt_kind))
        }
        b"B" => Some(Osc133::PromptEnd),
        b"C" => Some(Osc133::CommandStart),
        b"D" => {
            let mut exit_code: Option<i32> = None;
            let mut scanned_bytes = 0usize;
            for (idx, field) in fields.take(MAX_SCAN_FIELDS).enumerate() {
                scanned_bytes = scanned_bytes.saturating_add(field.len());
                if scanned_bytes > MAX_SCAN_BYTES {
                    break;
                }
                if idx == 0
                    && let Some(code) = parse_exit_code(field)
                {
                    exit_code = Some(code);
                    break;
                }
                if exit_code.is_none()
                    && let Some(raw) = field.strip_prefix(b"err=")
                    && let Some(code) = parse_exit_code(raw)
                {
                    exit_code = Some(code);
                }
            }
            Some(Osc133::CommandEnd(exit_code))
        }
        _ => None,
    }
}

fn parse_exit_code(bytes: &[u8]) -> Option<i32> {
    if bytes.is_empty() || bytes.len() > 16 {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    text.parse::<i32>().ok()
}

/// Monotonic coordinate in the primary-screen line stream:
/// `abs_line = grid.history_dropped() + global_line`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AbsPos {
    pub abs_line: u64,
    pub col: usize,
}

/// Current shell lifecycle phase reported via `OSC 133`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PromptPhase {
    /// No `OSC 133` sequence observed yet (or since RIS / replay).
    #[default]
    Unknown,
    /// Drawing prompt (`133;A` .. `133;B`).
    Prompt,
    /// Editing command input (`133;B` .. `133;C`).
    Input,
    /// Running a command (`133;C` .. `133;D` / next `133;A`).
    Executing,
    /// Command just finished (`133;D`), awaiting next `133;A`.
    AfterCommand,
}

/// Lifecycle state of one recorded command block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandStatus {
    /// Prompt drawn; no command executed yet.
    Prompt,
    /// Command currently executing (`133;C` received, no `133;D` yet).
    Running,
    /// Command finished, with optional exit status code.
    Finished(Option<i32>),
}

/// One prompt + optional command execution recorded on the primary screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandMark {
    /// Monotonic line where `133;A` arrived.
    pub prompt_line: u64,
    /// Logical `Row::id` of `prompt_line` when recorded.
    pub prompt_row_id: u64,
    /// End of prompt / start of user input (`133;B`), if seen.
    pub input_start: Option<AbsPos>,
    /// Start of command output (`133;C`), if seen.
    pub output_start: Option<AbsPos>,
    /// Logical `Row::id` of `output_start` for width-reflow remapping.
    pub output_start_row_id: Option<u64>,
    /// End of command output (`133;D` or implicit next `133;A`), if finished.
    pub output_end: Option<AbsPos>,
    /// Logical `Row::id` of `output_end` for width-reflow remapping.
    pub output_end_row_id: Option<u64>,
    /// Execution state and optional exit code.
    pub status: CommandStatus,
}

impl CommandMark {
    /// Highest monotonic line touched by this mark (exclusive `output_end` at
    /// column 0 is reduced by one when it moved past `prompt_line`).
    fn span_end_line(&self) -> u64 {
        if let Some(end) = self.output_end {
            if end.col == 0 && end.abs_line > self.prompt_line {
                return end.abs_line - 1;
            }
            return end.abs_line.max(self.prompt_line);
        }
        self.output_start
            .or(self.input_start)
            .map_or(self.prompt_line, |p| p.abs_line)
            .max(self.prompt_line)
    }
}

/// Side effects returned by [`PromptTracker::apply`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApplyResult {
    /// Visible marks changed (caller should bump the grid view version).
    pub visual_changed: bool,
    /// A command ended or a primary prompt started (caller should expire
    /// job-scoped OSC 7501 records).
    pub job_ended: bool,
}

/// Resolved global cell range for a command's output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputRange {
    pub start: CellPos,
    pub end: CellPos,
}

impl OutputRange {
    /// Convert to a [`Selection`]. For single-cell selections on multi-column
    /// grids, callers that want visual highlighting should prefer full-row
    /// endpoints (already applied by [`PromptTracker::output_range_for`] when
    /// output ends on a newline).
    pub fn into_selection(self) -> Selection {
        Selection {
            anchor: self.start,
            active: self.end,
        }
    }
}

/// Visible prompt indicators projected onto viewport rows, keyed into
/// `BgGeometry`'s retained cell quads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PromptMarksView {
    pub rows: Vec<(usize, CommandStatus)>,
}

impl PromptMarksView {
    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// Hovered prompt mark in the left gutter, rendered as a passive tooltip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PromptGutterHover {
    pub view_row: usize,
    pub status: CommandStatus,
    pub has_output: bool,
}

impl PromptGutterHover {
    pub fn tooltip_text(self) -> String {
        match (self.status, self.has_output) {
            (CommandStatus::Finished(Some(code)), true) => {
                format!("Exit {code} · Click to select output")
            }
            (CommandStatus::Finished(Some(code)), false) => format!("Exit {code}"),
            (CommandStatus::Running, true) => "Running · Click to select output".to_string(),
            (CommandStatus::Running, false) => "Running…".to_string(),
            (_, true) => "Click to select output".to_string(),
            (_, false) => "Prompt".to_string(),
        }
    }
}

/// Per-terminal `OSC 133` tracker (primary screen only).
#[derive(Debug, Default)]
pub struct PromptTracker {
    marks: VecDeque<CommandMark>,
    phase: PromptPhase,
    /// True once `133;C` or `133;D` has been observed since creation / reset.
    /// Shells that emit only `A`/`B` in `PS1` keep kernel `tcgetpgrp` fallback
    /// for detecting running jobs.
    has_command_lifecycle: bool,
    version: u64,
    finished_version: u64,
}

impl PromptTracker {
    pub fn phase(&self) -> PromptPhase {
        self.phase
    }

    pub fn has_command_lifecycle(&self) -> bool {
        self.has_command_lifecycle
    }

    #[allow(dead_code)] // Inspection helper for tests.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn finished_version(&self) -> u64 {
        self.finished_version
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.marks.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    #[allow(dead_code)]
    pub fn marks(&self) -> &VecDeque<CommandMark> {
        &self.marks
    }

    /// Apply one parsed `OSC 133` event at the current primary-screen cursor.
    pub fn apply(&mut self, event: Osc133, pos: AbsPos, row_id: u64) -> ApplyResult {
        let mut out = ApplyResult::default();
        match event {
            Osc133::PromptStart(PromptKind::Secondary) => return out,
            Osc133::PromptStart(PromptKind::Primary) => {
                out.job_ended = true;
                if self.phase == PromptPhase::Executing {
                    if let Some(last) = self.marks.back_mut()
                        && last.status == CommandStatus::Running
                    {
                        last.output_end = Some(pos);
                        last.output_end_row_id = Some(row_id);
                        last.status = CommandStatus::Finished(None);
                    }
                    self.finished_version = self.finished_version.wrapping_add(1);
                }
                self.phase = PromptPhase::Prompt;
                // Maintain strict ascending `prompt_line` order if cursor moved
                // up (e.g. `CUP` home without `ED 2`).
                while self
                    .marks
                    .back()
                    .is_some_and(|m| m.prompt_line > pos.abs_line)
                {
                    self.marks.pop_back();
                }
                // Redraw on the same prompt row (SIGWINCH, ZLE, Ctrl+L) updates
                // in place instead of duplicating marks.
                if let Some(last) = self.marks.back_mut()
                    && last.prompt_line == pos.abs_line
                    && last.status == CommandStatus::Prompt
                {
                    last.prompt_row_id = row_id;
                    last.input_start = None;
                    last.output_start = None;
                    last.output_start_row_id = None;
                    last.output_end = None;
                    last.output_end_row_id = None;
                } else {
                    if self
                        .marks
                        .back()
                        .is_some_and(|m| m.prompt_line == pos.abs_line)
                    {
                        self.marks.pop_back();
                    }
                    self.marks.push_back(CommandMark {
                        prompt_line: pos.abs_line,
                        prompt_row_id: row_id,
                        input_start: None,
                        output_start: None,
                        output_start_row_id: None,
                        output_end: None,
                        output_end_row_id: None,
                        status: CommandStatus::Prompt,
                    });
                    while self.marks.len() > MAX_MARKS {
                        self.marks.pop_front();
                    }
                }
                self.version = self.version.wrapping_add(1);
                out.visual_changed = true;
            }
            Osc133::PromptEnd => {
                if matches!(
                    self.phase,
                    PromptPhase::Unknown | PromptPhase::Prompt | PromptPhase::AfterCommand
                ) {
                    self.phase = PromptPhase::Input;
                }
                if let Some(last) = self.marks.back_mut()
                    && last.status == CommandStatus::Prompt
                {
                    last.input_start = Some(pos);
                }
            }
            Osc133::CommandStart => {
                self.has_command_lifecycle = true;
                self.phase = PromptPhase::Executing;
                if let Some(last) = self.marks.back_mut()
                    && last.status == CommandStatus::Prompt
                {
                    last.output_start = Some(pos);
                    last.output_start_row_id = Some(row_id);
                    last.status = CommandStatus::Running;
                } else {
                    while self
                        .marks
                        .back()
                        .is_some_and(|m| m.prompt_line >= pos.abs_line)
                    {
                        self.marks.pop_back();
                    }
                    self.marks.push_back(CommandMark {
                        prompt_line: pos.abs_line,
                        prompt_row_id: row_id,
                        input_start: None,
                        output_start: Some(pos),
                        output_start_row_id: Some(row_id),
                        output_end: None,
                        output_end_row_id: None,
                        status: CommandStatus::Running,
                    });
                    while self.marks.len() > MAX_MARKS {
                        self.marks.pop_front();
                    }
                }
                self.version = self.version.wrapping_add(1);
                out.visual_changed = true;
            }
            Osc133::CommandEnd(exit_code) => {
                self.has_command_lifecycle = true;
                let was_executing = self.phase == PromptPhase::Executing;
                self.phase = PromptPhase::AfterCommand;
                if was_executing {
                    out.job_ended = true;
                    self.finished_version = self.finished_version.wrapping_add(1);
                }
                if let Some(last) = self.marks.back_mut()
                    && last.status == CommandStatus::Running
                {
                    last.output_end = Some(pos);
                    last.output_end_row_id = Some(row_id);
                    last.status = CommandStatus::Finished(exit_code);
                    self.version = self.version.wrapping_add(1);
                    out.visual_changed = true;
                }
            }
        }
        out
    }

    /// Evict marks whose entire span has scrolled past `history_dropped`.
    /// Running commands stay until they finish so surviving output remains
    /// selectable even if the prompt itself scrolled off history.
    pub fn prune(&mut self, history_dropped: u64) {
        let mut removed = false;
        while let Some(front) = self.marks.front() {
            if front.status == CommandStatus::Running || front.span_end_line() >= history_dropped {
                break;
            }
            self.marks.pop_front();
            removed = true;
        }
        if removed {
            self.version = self.version.wrapping_add(1);
        }
    }

    /// Drop marks at or after `abs_line` (e.g. primary `ED 2` screen clear).
    /// Preserves [`Self::phase`] so an in-flight command still finishes cleanly.
    pub fn clear_from(&mut self, abs_line: u64) {
        let before = self.marks.len();
        self.marks.retain(|m| m.prompt_line < abs_line);
        if self.marks.len() != before {
            self.version = self.version.wrapping_add(1);
        }
    }

    /// Drop marks inside `[top_abs..=bottom_abs]` (e.g. primary `IL`/`DL`/
    /// region scroll that rotates live rows). Preserves [`Self::phase`].
    pub fn clear_range(&mut self, top_abs: u64, bottom_abs: u64) {
        let before = self.marks.len();
        self.marks
            .retain(|m| m.prompt_line < top_abs || m.prompt_line > bottom_abs);
        if self.marks.len() != before {
            self.version = self.version.wrapping_add(1);
        }
    }

    /// Drop marks past the live screen end after a height-shrinking resize.
    pub fn truncate_after(&mut self, abs_end: u64) {
        let before = self.marks.len();
        while self.marks.back().is_some_and(|m| m.prompt_line >= abs_end) {
            self.marks.pop_back();
        }
        if self.marks.len() != before {
            self.version = self.version.wrapping_add(1);
        }
    }

    /// Re-locate surviving marks' visual line indices by `Row::id` after a
    /// width-changing primary-screen reflow. Keeps prompt gutter bars, jumping,
    /// and command output ranges aligned when lines wrap or unwrap.
    pub fn remap_after_reflow(&mut self, grid: &Grid) {
        if self.marks.is_empty() || grid.is_alt() {
            return;
        }
        let mut spans: std::collections::HashMap<u64, Option<(usize, usize)>> =
            std::collections::HashMap::with_capacity(self.marks.len() * 3);
        for mark in &self.marks {
            spans.insert(mark.prompt_row_id, None);
            if let Some(id) = mark.output_start_row_id {
                spans.insert(id, None);
            }
            if let Some(id) = mark.output_end_row_id {
                spans.insert(id, None);
            }
        }
        let mut active_id: Option<u64> = None;
        grid.for_each_global_line(0, grid.total_lines(), |global, row| {
            let id = row.identity().0;
            if let Some(prev_id) = active_id {
                if let Some(Some((_, last))) = spans.get_mut(&prev_id) {
                    *last = global;
                }
            } else if let Some(slot) = spans.get_mut(&id) {
                match slot {
                    Some((_, last)) => *last = global,
                    None => *slot = Some((global, global)),
                }
                active_id = Some(id);
            }
            if !row.wrap().is_wrapped() {
                active_id = None;
            }
        });
        let dropped = grid.history_dropped();
        let mut updated = VecDeque::with_capacity(self.marks.len());
        for mut mark in self.marks.drain(..) {
            let prompt_span = spans.get(&mark.prompt_row_id).copied().flatten();
            let start_span = mark
                .output_start_row_id
                .and_then(|id| spans.get(&id).copied().flatten());
            let end_span = mark
                .output_end_row_id
                .and_then(|id| spans.get(&id).copied().flatten());
            if let Some((first, _)) = prompt_span {
                mark.prompt_line = dropped + first as u64;
            } else if mark.status != CommandStatus::Running && end_span.is_none() {
                continue;
            } else {
                mark.prompt_line = dropped.saturating_sub(1);
            }
            if let Some(start) = mark.output_start.as_mut() {
                if let Some((first, _)) = start_span {
                    start.abs_line = dropped + first as u64;
                } else {
                    start.abs_line = dropped;
                    start.col = 0;
                }
            }
            if let Some(end) = mark.output_end.as_mut()
                && let Some((first, last)) = end_span
            {
                if end.col == 0 {
                    end.abs_line = dropped + first as u64;
                } else {
                    end.abs_line = dropped + last as u64;
                }
            }
            updated.push_back(mark);
        }
        self.marks = updated;
        self.version = self.version.wrapping_add(1);
    }

    /// Full reset (RIS or replayed scrollback dump).
    pub fn clear(&mut self) {
        let had = !self.marks.is_empty();
        self.marks.clear();
        self.phase = PromptPhase::Unknown;
        self.has_command_lifecycle = false;
        if had {
            self.version = self.version.wrapping_add(1);
        }
    }

    /// Verify a mark's prompt row still lives in `grid` with the same `Row::id`.
    fn prompt_row_alive(mark: &CommandMark, grid: &Grid) -> bool {
        let dropped = grid.history_dropped();
        if mark.prompt_line < dropped {
            return false;
        }
        let Ok(global) = usize::try_from(mark.prompt_line - dropped) else {
            return false;
        };
        grid.global_line(global)
            .is_some_and(|row| row.identity().0 == mark.prompt_row_id)
    }

    /// Target scroll offset for jumping to the previous prompt above the
    /// current viewport top. `None` on alt screen or when no earlier prompt
    /// survives in scrollback.
    pub fn prev_prompt_offset(&self, grid: &Grid) -> Option<usize> {
        if grid.is_alt() || self.marks.is_empty() {
            return None;
        }
        let dropped = grid.history_dropped();
        let sb = grid.scrollback_len();
        let view_top_abs = dropped + sb.saturating_sub(grid.scroll_offset()) as u64;
        // First mark with `prompt_line >= view_top_abs`; scan backwards from it.
        let idx = self.marks.partition_point(|m| m.prompt_line < view_top_abs);
        for mark in self.marks.range(..idx).rev() {
            if mark.prompt_line < dropped {
                break;
            }
            if Self::prompt_row_alive(mark, grid) {
                let sb_end = dropped + sb as u64;
                let offset = sb_end.saturating_sub(mark.prompt_line) as usize;
                return Some(offset.min(sb));
            }
        }
        None
    }

    /// Target scroll offset for jumping to the next prompt below the current
    /// viewport top (clamping to `0` / live bottom when already past the last
    /// scrollback prompt). `None` on alt screen or already at live bottom.
    pub fn next_prompt_offset(&self, grid: &Grid) -> Option<usize> {
        if grid.is_alt() || grid.scroll_offset() == 0 {
            return None;
        }
        let dropped = grid.history_dropped();
        let sb = grid.scrollback_len();
        let sb_end = dropped + sb as u64;
        let view_top_abs = dropped + sb.saturating_sub(grid.scroll_offset()) as u64;
        let idx = self
            .marks
            .partition_point(|m| m.prompt_line <= view_top_abs);
        for mark in self.marks.range(idx..) {
            if !Self::prompt_row_alive(mark, grid) {
                continue;
            }
            if mark.prompt_line <= sb_end {
                return Some((sb_end - mark.prompt_line) as usize);
            }
            return Some(0);
        }
        // Only jump to live bottom when at least one prompt mark exists.
        self.marks
            .iter()
            .any(|m| Self::prompt_row_alive(m, grid))
            .then_some(0)
    }

    /// Project visible prompt indicators onto viewport rows for the renderer.
    pub fn view(&self, grid: &Grid, mode: PromptIndicatorMode) -> PromptMarksView {
        if grid.is_alt() || mode == PromptIndicatorMode::Off || self.marks.is_empty() {
            return PromptMarksView::default();
        }
        let dropped = grid.history_dropped();
        let base_global = grid.scrollback_len().saturating_sub(grid.scroll_offset());
        let view_start = dropped + base_global as u64;
        let view_end = view_start + grid.rows() as u64;
        let first = self.marks.partition_point(|m| m.prompt_line < view_start);
        let mut rows = Vec::new();
        for mark in self.marks.range(first..) {
            if mark.prompt_line >= view_end {
                break;
            }
            if !mode.shows(mark.status) || !Self::prompt_row_alive(mark, grid) {
                continue;
            }
            rows.push(((mark.prompt_line - view_start) as usize, mark.status));
        }
        PromptMarksView { rows }
    }

    /// Visible mark on `view_row` that paints an indicator under `mode`.
    pub fn mark_at_view_row(
        &self,
        grid: &Grid,
        view_row: usize,
        mode: PromptIndicatorMode,
    ) -> Option<CommandMark> {
        if grid.is_alt() || mode == PromptIndicatorMode::Off || view_row >= grid.rows() {
            return None;
        }
        let dropped = grid.history_dropped();
        let base_global = grid.scrollback_len().saturating_sub(grid.scroll_offset());
        let target_abs = dropped + (base_global + view_row) as u64;
        let idx = self
            .marks
            .binary_search_by_key(&target_abs, |m| m.prompt_line)
            .ok()?;
        let mark = self.marks[idx];
        (mode.shows(mark.status) && Self::prompt_row_alive(&mark, grid)).then_some(mark)
    }

    /// Resolve the current global cell range of `mark`'s command output.
    /// Returns `None` on alt screen, when the command produced no output, or
    /// when all of its output has been evicted from scrollback.
    pub fn output_range_for(&self, mark: &CommandMark, grid: &Grid) -> Option<OutputRange> {
        if grid.is_alt() || grid.cols() == 0 || grid.rows() == 0 {
            return None;
        }
        let mut start = mark.output_start?;
        let dropped = grid.history_dropped();
        let sb = grid.scrollback_len();
        let total_lines = grid.total_lines();
        let end = match mark.output_end {
            Some(end) => end,
            None if mark.status == CommandStatus::Running => {
                let cursor = grid.cursor();
                AbsPos {
                    abs_line: dropped + (sb + cursor.y) as u64,
                    col: cursor.x,
                }
            }
            None => return None,
        };
        if (end.abs_line, end.col) <= (start.abs_line, start.col) {
            return None;
        }
        // Rare shells emit `133;C` at the end of the command line before the
        // newline. Skip the blank tail of that line when output starts below.
        if start.col > 0
            && start.abs_line < end.abs_line
            && start.abs_line >= dropped
            && let Ok(g) = usize::try_from(start.abs_line - dropped)
            && let Some(row) = grid.global_line(g)
            && row
                .iter()
                .skip(start.col)
                .all(|c| c.width == 1 && c.ch == ' ' && c.extra.is_none())
        {
            start = AbsPos {
                abs_line: start.abs_line + 1,
                col: 0,
            };
        }
        let cols = grid.cols();
        let (end_abs, mut end_col, full_rows) = if end.col == 0 {
            if end.abs_line <= start.abs_line {
                return None;
            }
            (end.abs_line - 1, cols - 1, start.col == 0)
        } else {
            (end.abs_line, (end.col - 1).min(cols - 1), false)
        };
        if end_abs < dropped {
            return None;
        }
        let (start_global, start_col) = if start.abs_line < dropped {
            (0, 0)
        } else {
            let g = usize::try_from(start.abs_line - dropped).ok()?;
            if g >= total_lines {
                return None;
            }
            (g, start.col.min(cols - 1))
        };
        let end_global = usize::try_from(end_abs - dropped)
            .ok()?
            .min(total_lines - 1);
        if full_rows && start_col == 0 {
            end_col = cols - 1;
        }
        if (end_global, end_col) < (start_global, start_col) {
            return None;
        }
        Some(OutputRange {
            start: CellPos {
                x: start_col,
                y: start_global,
            },
            end: CellPos {
                x: end_col,
                y: end_global,
            },
        })
    }

    /// Output range for keyboard/menu Select or Copy Command Output:
    /// - At live bottom (`scroll_offset == 0`): most recent command with output.
    /// - While scrolled (`scroll_offset > 0`): command covering `view_top`,
    ///   falling back to the nearest preceding command with output.
    pub fn target_output_range(&self, grid: &Grid) -> Option<OutputRange> {
        if grid.is_alt() || self.marks.is_empty() {
            return None;
        }
        if grid.scroll_offset() > 0 {
            let dropped = grid.history_dropped();
            let view_top_abs =
                dropped + grid.scrollback_len().saturating_sub(grid.scroll_offset()) as u64;
            let idx = self
                .marks
                .partition_point(|m| m.prompt_line <= view_top_abs);
            for mark in self.marks.range(..idx).rev() {
                if let Some(range) = self.output_range_for(mark, grid) {
                    return Some(range);
                }
            }
            return None;
        }
        for mark in self.marks.iter().rev() {
            if let Some(range) = self.output_range_for(mark, grid) {
                return Some(range);
            }
        }
        None
    }

    /// Output range of the command block covering `abs_line` (for
    /// quadruple-clicking anywhere on a command or its output).
    pub fn output_range_at(&self, grid: &Grid, abs_line: u64) -> Option<OutputRange> {
        if grid.is_alt() || self.marks.is_empty() {
            return None;
        }
        let idx = self.marks.partition_point(|m| m.prompt_line <= abs_line);
        let mark = self.marks.get(idx.checked_sub(1)?)?;
        let in_span = mark.status == CommandStatus::Running || abs_line <= mark.span_end_line();
        if !in_span {
            return None;
        }
        self.output_range_for(mark, grid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;

    fn parse_str(s: &str) -> Option<Osc133> {
        parse(s.as_bytes().split(|&b| b == b';'))
    }

    #[test]
    fn parses_osc133_marks_params_and_exit_codes() {
        assert_eq!(
            parse_str("A"),
            Some(Osc133::PromptStart(PromptKind::Primary))
        );
        assert_eq!(
            parse_str("A;k=i;aid=123"),
            Some(Osc133::PromptStart(PromptKind::Primary))
        );
        assert_eq!(
            parse_str("A;k=c"),
            Some(Osc133::PromptStart(PromptKind::Secondary))
        );
        assert_eq!(
            parse_str("A;k=r"),
            Some(Osc133::PromptStart(PromptKind::Secondary))
        );
        assert_eq!(
            parse_str("A;k=s"),
            Some(Osc133::PromptStart(PromptKind::Secondary))
        );
        assert_eq!(
            parse_str("A;k=c;k=i"),
            Some(Osc133::PromptStart(PromptKind::Primary))
        );
        assert_eq!(parse_str("B"), Some(Osc133::PromptEnd));
        assert_eq!(parse_str("C"), Some(Osc133::CommandStart));
        assert_eq!(parse_str("C;cmdline=ls -la"), Some(Osc133::CommandStart));
        assert_eq!(parse_str("D"), Some(Osc133::CommandEnd(None)));
        assert_eq!(parse_str("D;0"), Some(Osc133::CommandEnd(Some(0))));
        assert_eq!(
            parse_str("D;127;aid=99"),
            Some(Osc133::CommandEnd(Some(127)))
        );
        assert_eq!(parse_str("D;-1"), Some(Osc133::CommandEnd(Some(-1))));
        assert_eq!(parse_str("D;;aid=99"), Some(Osc133::CommandEnd(None)));
        assert_eq!(parse_str("D;aid=99"), Some(Osc133::CommandEnd(None)));
        assert_eq!(
            parse_str("D;aid=99;err=2"),
            Some(Osc133::CommandEnd(Some(2)))
        );
        assert_eq!(
            parse_str("D;999999999999999999999"),
            Some(Osc133::CommandEnd(None))
        );
        assert_eq!(parse_str("D;notanumber"), Some(Osc133::CommandEnd(None)));
        assert_eq!(parse_str("P;k=i"), None);
        assert_eq!(parse_str(""), None);
    }

    #[test]
    fn parser_bounds_oversized_payloads_with_zero_allocations() {
        let huge = vec![b'x'; 1 << 20];
        let fields: [&[u8]; 3] = [b"A", &huge, b"k=c"];
        let (calls, _, bytes) = crate::perf_bench::allocation_counts(|| {
            // Exceeding MAX_SCAN_BYTES stops scanning early without allocating.
            assert_eq!(
                parse(fields.into_iter()),
                Some(Osc133::PromptStart(PromptKind::Primary))
            );
        });
        assert_eq!(calls, 0);
        assert_eq!(bytes, 0);
    }

    #[test]
    fn indicator_mode_rules() {
        assert_eq!(
            PromptIndicatorMode::from_config("all"),
            PromptIndicatorMode::All
        );
        assert_eq!(
            PromptIndicatorMode::from_config("ERRORS"),
            PromptIndicatorMode::Errors
        );
        assert_eq!(
            PromptIndicatorMode::from_config("off"),
            PromptIndicatorMode::Off
        );
        assert_eq!(
            PromptIndicatorMode::from_config("unknown"),
            PromptIndicatorMode::All
        );
        assert_eq!(PromptIndicatorMode::Off.gutter_points(), 0.0);
        assert_eq!(
            PromptIndicatorMode::All.gutter_points(),
            PROMPT_GUTTER_POINTS
        );
        assert_eq!(
            PromptIndicatorMode::Errors.gutter_points(),
            PROMPT_GUTTER_POINTS
        );

        assert!(PromptIndicatorMode::All.shows(CommandStatus::Running));
        assert!(PromptIndicatorMode::All.shows(CommandStatus::Finished(Some(0))));
        assert!(PromptIndicatorMode::All.shows(CommandStatus::Finished(Some(1))));
        assert!(!PromptIndicatorMode::All.shows(CommandStatus::Prompt));
        assert!(!PromptIndicatorMode::All.shows(CommandStatus::Finished(None)));

        assert!(!PromptIndicatorMode::Errors.shows(CommandStatus::Running));
        assert!(!PromptIndicatorMode::Errors.shows(CommandStatus::Finished(Some(0))));
        assert!(PromptIndicatorMode::Errors.shows(CommandStatus::Finished(Some(2))));

        assert!(!PromptIndicatorMode::Off.shows(CommandStatus::Finished(Some(1))));
    }

    #[test]
    fn state_machine_dedups_redraws_and_ignores_stale_d_without_c() {
        let mut tracker = PromptTracker::default();
        let r1 = tracker.apply(
            Osc133::PromptStart(PromptKind::Primary),
            AbsPos {
                abs_line: 0,
                col: 0,
            },
            10,
        );
        assert!(r1.visual_changed && r1.job_ended);
        assert_eq!(tracker.phase(), PromptPhase::Prompt);
        assert_eq!(tracker.len(), 1);

        // Redraw on the same line replaces in place.
        tracker.apply(
            Osc133::PromptStart(PromptKind::Primary),
            AbsPos {
                abs_line: 0,
                col: 0,
            },
            10,
        );
        assert_eq!(tracker.len(), 1);

        // Secondary prompt (PS2) does not create a new mark or end execution.
        tracker.apply(
            Osc133::PromptStart(PromptKind::Secondary),
            AbsPos {
                abs_line: 1,
                col: 0,
            },
            11,
        );
        assert_eq!(tracker.len(), 1);

        // Empty-Enter `D;1` without `C` must not paint stale exit status onto
        // the unexecuted prompt or claim a command finished.
        let before_finished = tracker.finished_version();
        let d_empty = tracker.apply(
            Osc133::CommandEnd(Some(1)),
            AbsPos {
                abs_line: 1,
                col: 0,
            },
            11,
        );
        assert!(!d_empty.job_ended);
        assert_eq!(tracker.finished_version(), before_finished);
        assert_eq!(tracker.marks()[0].status, CommandStatus::Prompt);

        // Real command: A -> B -> C -> D;0
        tracker.apply(
            Osc133::PromptStart(PromptKind::Primary),
            AbsPos {
                abs_line: 2,
                col: 0,
            },
            12,
        );
        tracker.apply(
            Osc133::PromptEnd,
            AbsPos {
                abs_line: 2,
                col: 2,
            },
            12,
        );
        assert_eq!(tracker.phase(), PromptPhase::Input);
        tracker.apply(
            Osc133::CommandStart,
            AbsPos {
                abs_line: 3,
                col: 0,
            },
            13,
        );
        assert_eq!(tracker.phase(), PromptPhase::Executing);
        assert!(tracker.has_command_lifecycle());
        let d = tracker.apply(
            Osc133::CommandEnd(Some(0)),
            AbsPos {
                abs_line: 5,
                col: 0,
            },
            15,
        );
        assert!(d.visual_changed && d.job_ended);
        assert_eq!(tracker.finished_version(), before_finished + 1);
        assert_eq!(
            tracker.marks().back().unwrap().status,
            CommandStatus::Finished(Some(0))
        );
    }

    #[test]
    fn enforces_max_marks_cap() {
        let mut tracker = PromptTracker::default();
        for line in 0..(MAX_MARKS as u64 + 50) {
            tracker.apply(
                Osc133::PromptStart(PromptKind::Primary),
                AbsPos {
                    abs_line: line,
                    col: 0,
                },
                line + 1,
            );
        }
        assert_eq!(tracker.len(), MAX_MARKS);
        assert_eq!(tracker.marks().front().unwrap().prompt_line, 50);
    }

    #[test]
    fn prompt_jumping_and_output_ranges_work_across_scrollback() {
        let mut grid = Grid::new(20, 4, Theme::default());
        let mut tracker = PromptTracker::default();
        let record_prompt = |grid: &Grid, tracker: &mut PromptTracker| {
            let y = grid.cursor().y;
            let abs = grid.history_dropped() + (grid.scrollback_len() + y) as u64;
            let id = grid
                .global_line(grid.scrollback_len() + y)
                .unwrap()
                .identity()
                .0;
            tracker.apply(
                Osc133::PromptStart(PromptKind::Primary),
                AbsPos {
                    abs_line: abs,
                    col: grid.cursor().x,
                },
                id,
            );
        };
        let record_cmd = |grid: &Grid, tracker: &mut PromptTracker| {
            let y = grid.cursor().y;
            let abs = grid.history_dropped() + (grid.scrollback_len() + y) as u64;
            let id = grid
                .global_line(grid.scrollback_len() + y)
                .unwrap()
                .identity()
                .0;
            tracker.apply(
                Osc133::CommandStart,
                AbsPos {
                    abs_line: abs,
                    col: grid.cursor().x,
                },
                id,
            );
        };
        let record_end = |grid: &Grid, tracker: &mut PromptTracker, code: i32| {
            let y = grid.cursor().y;
            let abs = grid.history_dropped() + (grid.scrollback_len() + y) as u64;
            let id = grid
                .global_line(grid.scrollback_len() + y)
                .unwrap()
                .identity()
                .0;
            tracker.apply(
                Osc133::CommandEnd(Some(code)),
                AbsPos {
                    abs_line: abs,
                    col: grid.cursor().x,
                },
                id,
            );
        };
        let write_line = |grid: &mut Grid, s: &str| {
            for c in s.chars() {
                grid.put_char(c);
            }
            grid.newline();
        };

        // Command 1 at line 0, output lines 1..=2.
        record_prompt(&grid, &mut tracker);
        write_line(&mut grid, "$ cmd1");
        record_cmd(&grid, &mut tracker);
        write_line(&mut grid, "out1a");
        write_line(&mut grid, "out1b");
        record_end(&grid, &mut tracker, 0);

        // Command 2 at line 3, empty output.
        record_prompt(&grid, &mut tracker);
        write_line(&mut grid, "$ true");
        record_cmd(&grid, &mut tracker);
        record_end(&grid, &mut tracker, 0);

        // Command 3 at line 4, output lines 5..=7, exit 2.
        record_prompt(&grid, &mut tracker);
        write_line(&mut grid, "$ cmd3");
        record_cmd(&grid, &mut tracker);
        write_line(&mut grid, "err1");
        write_line(&mut grid, "err2");
        write_line(&mut grid, "err3");
        record_end(&grid, &mut tracker, 2);

        // Prompt 4 at line 8 (idle at bottom).
        record_prompt(&grid, &mut tracker);
        for c in "$ ".chars() {
            grid.put_char(c);
        }

        // Scrollback has 5 rows (lines 0..5), live screen has 4 rows (lines 5..9).
        assert_eq!(grid.scrollback_len(), 5);
        assert_eq!(grid.scroll_offset(), 0);

        // At live bottom: target output is Command 3 (lines 5..=7).
        let target = tracker.target_output_range(&grid).unwrap();
        assert_eq!(target.start, CellPos { x: 0, y: 5 });
        assert_eq!(target.end, CellPos { x: 19, y: 7 });

        // Jump prev: from view_top=5 -> prompt at 4 (offset 1) -> prompt at 3 (offset 2) -> prompt at 0 (offset 5) -> None.
        let off1 = tracker.prev_prompt_offset(&grid).unwrap();
        assert_eq!(off1, 1);
        grid.scroll_to_offset(off1);
        assert_eq!(tracker.prev_prompt_offset(&grid), Some(2));
        grid.scroll_to_offset(2);
        // At prompt 2 (line 3, empty output), target falls back to Command 1 (lines 1..=2).
        let t_empty = tracker.target_output_range(&grid).unwrap();
        assert_eq!(t_empty.start, CellPos { x: 0, y: 1 });
        assert_eq!(t_empty.end, CellPos { x: 19, y: 2 });

        assert_eq!(tracker.prev_prompt_offset(&grid), Some(5));
        grid.scroll_to_offset(5);
        assert_eq!(tracker.prev_prompt_offset(&grid), None);

        // Jump next walks back forward: 0 -> 3 (offset 2) -> 4 (offset 1) -> live bottom (0) -> None.
        assert_eq!(tracker.next_prompt_offset(&grid), Some(2));
        grid.scroll_to_offset(2);
        assert_eq!(tracker.next_prompt_offset(&grid), Some(1));
        grid.scroll_to_offset(1);
        assert_eq!(tracker.next_prompt_offset(&grid), Some(0));
        grid.scroll_to_offset(0);
        assert_eq!(tracker.next_prompt_offset(&grid), None);

        // Output lookup by clicked line: line 2 belongs to Command 1; line 8 (idle prompt) has None.
        let at_2 = tracker.output_range_at(&grid, 2).unwrap();
        assert_eq!(at_2.start.y, 1);
        assert_eq!(at_2.end.y, 2);
        assert_eq!(tracker.output_range_at(&grid, 8), None);
    }

    #[test]
    fn output_without_trailing_newline_excludes_trailing_prompt_cols() {
        let mut grid = Grid::new(20, 4, Theme::default());
        let mut tracker = PromptTracker::default();
        let id0 = grid.global_line(0).unwrap().identity().0;
        tracker.apply(
            Osc133::PromptStart(PromptKind::Primary),
            AbsPos {
                abs_line: 0,
                col: 0,
            },
            id0,
        );
        for c in "$ printf hi".chars() {
            grid.put_char(c);
        }
        grid.newline();
        let id1 = grid.global_line(1).unwrap().identity().0;
        tracker.apply(
            Osc133::CommandStart,
            AbsPos {
                abs_line: 1,
                col: 0,
            },
            id1,
        );
        grid.put_char('h');
        grid.put_char('i');
        tracker.apply(
            Osc133::CommandEnd(Some(0)),
            AbsPos {
                abs_line: 1,
                col: 2,
            },
            id1,
        );
        let range = tracker.target_output_range(&grid).unwrap();
        assert_eq!(range.start, CellPos { x: 0, y: 1 });
        assert_eq!(range.end, CellPos { x: 1, y: 1 });
    }
}
