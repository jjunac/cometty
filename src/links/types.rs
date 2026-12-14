//! Shared core types, constants, and span-mapping primitives for [`crate::links`].
//!
//! Intentionally free of `crate::grid` and sibling-module imports so every
//! submodule (`open`, `path`, `wrap`, `detect`) forms a clean acyclic graph.

use std::path::PathBuf;

/// Longest URI or local path handed to an opener (bytes). Longer OSC 8
/// payloads are logged and ignored at the grid (see `grid::link`).
pub const MAX_URI_CHARS: usize = 4096;

/// Maximum unique filesystem existence probes performed per `HintView` build.
/// Bounds UI-thread `stat()` work even on screens packed with fake path tokens.
pub const MAX_PATH_PROBES: usize = 256;

/// Literal prefixes that start a web URL candidate. `mailto:` needs no `//`;
/// `www.` is accepted without a scheme (normalized to `https://` at open).
pub(super) const WEB_PREFIXES: [&str; 5] = ["http://", "https://", "ftp://", "mailto:", "www."];

/// Prefixes scanned when local `file://` URLs are also enabled.
pub(super) const ALL_URL_PREFIXES: [&str; 6] = [
    "http://", "https://", "ftp://", "mailto:", "www.", "file://",
];

/// One detected plain-text URL or path on a visual row, in inclusive column
/// space. The last column may be a wide continuation so both halves hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkSpan {
    pub start: usize,
    pub end: usize,
}

/// Resolved local filesystem path with optional 1-based line and column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTarget {
    pub path: PathBuf,
    pub line: Option<u32>,
    pub col: Option<u32>,
}

/// Resolved clickable target: either a web/remote URI or a local filesystem
/// target. Keeping them distinct guarantees callers of the web-only `open()`
/// API (such as the updater) can never open `file://` targets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    Url(String),
    File(FileTarget),
}

/// One detected link or path on a visual row, with its column span and target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedLink {
    pub span: LinkSpan,
    pub target: LinkTarget,
}

/// Detection inputs shared between `HintView::build_with` and click
/// resolution (`detected_link_at` / `resolve_osc8_uri`).
#[derive(Clone, Copy, Debug)]
pub struct LinkContext<'a> {
    pub detect_urls: bool,
    pub open_files: bool,
    pub detect_paths: bool,
    pub cwd: Option<&'a str>,
    pub home: Option<&'a str>,
    pub local_host: Option<&'a str>,
    pub platform: Platform,
}

impl<'a> LinkContext<'a> {
    /// Web-only context (no `file://` or local path probing).
    pub fn web_only(detect_urls: bool) -> Self {
        Self {
            detect_urls,
            open_files: false,
            detect_paths: false,
            cwd: None,
            home: None,
            local_host: None,
            platform: platform(),
        }
    }
}

/// OS opener families (kept explicit so command builders are testable without
/// `cfg` branching).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Macos,
    Linux,
    Windows,
}

pub fn platform() -> Platform {
    if cfg!(target_os = "macos") {
        Platform::Macos
    } else if cfg!(target_os = "windows") {
        Platform::Windows
    } else {
        Platform::Linux
    }
}

/// One cluster's slice of a single- or multi-row haystack.
pub(super) struct Span {
    pub(super) start: usize,
    pub(super) len: usize,
    pub(super) row: usize,
    pub(super) col: usize,
    pub(super) width: u8,
}

/// One row's inclusive column slice of a detected plain-text link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RowLinkSpan {
    pub(super) row: usize,
    pub(super) start: usize,
    pub(super) end: usize,
}

/// One detected plain-text link spanning one or more rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MultiDetectedLink {
    pub(super) spans: Vec<RowLinkSpan>,
    pub(super) target: LinkTarget,
}

/// True when `s` starts with a Windows drive prefix (`C:\...` or `C:/...`).
pub(super) fn is_windows_drive_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

/// Unicode Box Drawing (`U+2500..=U+257F`) and Block Elements (`U+2580..=U+259F`):
/// TUI pane borders and frames (`│`, `┃`, `║`, `▏`, `▕`, `─`, `╭`, `╯`, …)
/// never belong inside a plain-text URL or unquoted local path.
pub(super) fn is_box_or_block_char(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259F}')
}

/// A URL continues while the char is not whitespace/control, not a box/block
/// border, and not one of the delimiters that commonly wrap URLs in prose
/// (`<https://x>`).
pub(super) fn is_url_char(c: char) -> bool {
    !c.is_whitespace()
        && !c.is_control()
        && !matches!(c, '<' | '>' | '"' | '`')
        && !is_box_or_block_char(c)
}

/// Earliest known prefix at or after `from`.
pub(super) fn find_prefix<'a>(
    hay: &str,
    from: usize,
    prefixes: &[&'a str],
) -> Option<(usize, &'a str)> {
    let mut best: Option<(usize, &'a str)> = None;
    for &prefix in prefixes {
        if let Some(rel) = hay[from..].find(prefix) {
            let at = from + rel;
            if best.is_none_or(|(b, _)| at < b) {
                best = Some((at, prefix));
            }
        }
    }
    best
}

pub(super) fn spans_unclaimed(claimed: &[bool], first: usize, last: usize) -> bool {
    claimed
        .get(first..=last)
        .is_some_and(|slice| slice.iter().all(|&c| !c))
}

pub(super) fn claim_spans(claimed: &mut [bool], first: usize, last: usize) {
    if let Some(slice) = claimed.get_mut(first..=last) {
        slice.fill(true);
    }
}

/// Map a byte range `[start, start + len)` to inclusive indices in `spans`.
pub(super) fn span_index_range(spans: &[Span], start: usize, len: usize) -> Option<(usize, usize)> {
    if len == 0 {
        return None;
    }
    let end = start + len;
    let first = spans.partition_point(|s| s.start + s.len <= start);
    if first >= spans.len() || spans[first].start > start {
        return None;
    }
    let past_last = spans.partition_point(|s| s.start < end);
    if past_last == 0 {
        return None;
    }
    let last = past_last - 1;
    if last < first || spans[last].start + spans[last].len < end {
        return None;
    }
    Some((first, last))
}

/// Collapse contiguous `spans[first..=last]` into one inclusive [`RowLinkSpan`]
/// per touched row, covering any trailing wide continuation so both halves hit.
pub(super) fn collect_row_spans(spans: &[Span], first: usize, last: usize) -> Vec<RowLinkSpan> {
    let mut out: Vec<RowLinkSpan> = Vec::new();
    for s in &spans[first..=last] {
        let end_col = if s.width == 2 { s.col + 1 } else { s.col };
        if let Some(prev) = out.last_mut()
            && prev.row == s.row
        {
            prev.end = prev.end.max(end_col);
        } else {
            out.push(RowLinkSpan {
                row: s.row,
                start: s.col,
                end: end_col,
            });
        }
    }
    out
}
