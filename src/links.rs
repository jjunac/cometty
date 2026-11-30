//! Hyperlink and local path model: OSC 8 runs, plain-text URL/path detection,
//! safety guardrails, and opening.
//!
//! Pure, toolkit-free state (like [`crate::search`]) so it stays
//! unit-testable: the grid stores per-cell OSC 8 ids, [`HintView`] projects
//! the link runs of the visible rows for the renderer, and the app resolves
//! clicks against the same helpers.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use crate::config::LinksConfig;
use crate::grid::{Cell, Grid, RowView, RowWrap};

/// Longest URI or local path handed to an opener (bytes). Longer OSC 8
/// payloads are logged and ignored at the grid (see `grid::link`).
pub const MAX_URI_CHARS: usize = 4096;

/// Maximum unique filesystem existence probes performed per [`HintView`] build.
/// Bounds UI-thread `stat()` work even on screens packed with fake path tokens.
pub const MAX_PATH_PROBES: usize = 256;

/// Maximum rows walked backward/forward when expanding a multi-line link.
/// Together with [`MAX_URI_CHARS`], keeps detection strictly bounded even on a
/// pathological stream of thousands of consecutive wrapped rows.
const MAX_LINK_WRAP_ROWS: usize = 128;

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
/// target. Keeping them distinct guarantees callers of the web-only [`open`]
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

/// Detection inputs shared between [`HintView::build_with`] and click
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

/// URL schemes allowed through the web-only opener ([`sanitize_uri`] /
/// [`open_command`] / [`open`]). Local `file://` links go through the separate
/// [`parse_file_uri`] / [`open_target`] path with host, existence, and
/// executable guardrails.
const ALLOWED_SCHEMES: [&str; 4] = ["http", "https", "ftp", "mailto"];

/// Literal prefixes that start a web URL candidate. `mailto:` needs no `//`;
/// `www.` is accepted without a scheme (normalized to `https://` at open).
const WEB_PREFIXES: [&str; 5] = ["http://", "https://", "ftp://", "mailto:", "www."];

/// Prefixes scanned when local `file://` URLs are also enabled.
const ALL_URL_PREFIXES: [&str; 6] = [
    "http://", "https://", "ftp://", "mailto:", "www.", "file://",
];

/// macOS bundle / launcher / installer extensions that must be revealed in
/// Finder instead of launched. Checked case-insensitively on both the clicked
/// path and its canonical target (including directory bundles like `.app`).
const MACOS_BUNDLE_EXTS: &[&str] = &[
    "app",
    "command",
    "tool",
    "action",
    "workflow",
    "scpt",
    "scptd",
    "applescript",
    "osa",
    "osax",
    "pkg",
    "mpkg",
    "dmg",
    "iso",
    "terminal",
    "inetloc",
    "webloc",
    "fileloc",
    "prefpane",
    "qlgenerator",
    "kext",
    "plugin",
    "bundle",
    "xpc",
    "appex",
    "mobileconfig",
    "jar",
];

/// Linux desktop/installer/executable package extensions revealed instead of
/// launched.
const LINUX_BUNDLE_EXTS: &[&str] = &[
    "desktop",
    "appimage",
    "flatpakref",
    "snap",
    "run",
    "deb",
    "rpm",
    "jar",
];

/// Windows executable, script, shortcut, and installer extensions revealed
/// instead of launched.
const WINDOWS_BUNDLE_EXTS: &[&str] = &[
    "exe", "bat", "cmd", "com", "msi", "msp", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf",
    "wsh", "scr", "pif", "lnk", "hta", "reg", "cpl", "inf", "msc", "url", "jar",
];

/// Cached, bounded filesystem existence prober for one row/view scan.
struct ProbeCache<F> {
    probe: F,
    seen: HashMap<PathBuf, bool>,
    remaining: usize,
}

impl<F: FnMut(&Path) -> bool> ProbeCache<F> {
    fn new(probe: F, limit: usize) -> Self {
        Self {
            probe,
            seen: HashMap::new(),
            remaining: limit,
        }
    }

    fn exists(&mut self, path: &Path) -> bool {
        if let Some(&cached) = self.seen.get(path) {
            return cached;
        }
        if self.remaining == 0 {
            return false;
        }
        self.remaining -= 1;
        let ok = (self.probe)(path);
        self.seen.insert(path.to_path_buf(), ok);
        ok
    }
}

/// Real filesystem existence check: accepts regular files and directories,
/// rejecting broken symlinks, FIFOs, sockets, and device nodes.
fn fs_path_exists(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() || meta.is_dir())
}

/// Resolve a column to its cluster lead (mirrors `selection::resolve_lead`:
/// a continuation maps back to the wide lead).
fn resolve_lead(row: &[Cell], x: usize) -> usize {
    if row.is_empty() {
        return 0;
    }
    let mut x = x.min(row.len() - 1);
    if row[x].width == 0 && x > 0 {
        x -= 1;
    }
    x
}

fn resolve_lead_view(row: &RowView<'_>, x: usize) -> usize {
    let len = row.len();
    if len == 0 {
        return 0;
    }
    let mut x = x.min(len - 1);
    if row.get(x).is_some_and(|c| c.width == 0) && x > 0 {
        x -= 1;
    }
    x
}

/// One visual row slice participating in a logical line or TUI pane chain.
#[derive(Clone, Copy, Debug)]
struct RowSegment {
    /// Index into the caller's row slice.
    row: usize,
    /// Inclusive column range included from `rows[row]`.
    col_start: usize,
    col_end: usize,
}

/// One cluster's slice of a single- or multi-row haystack.
struct Span {
    start: usize,
    len: usize,
    row: usize,
    col: usize,
    width: u8,
}

/// One row's inclusive column slice of a detected plain-text link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowLinkSpan {
    row: usize,
    start: usize,
    end: usize,
}

/// One detected plain-text link spanning one or more rows.
#[derive(Clone, Debug, PartialEq, Eq)]
struct MultiDetectedLink {
    spans: Vec<RowLinkSpan>,
    target: LinkTarget,
}

/// Build the lead-only haystack, byte->(row, col) span table, and per-span
/// claimed bitmap for an ordered list of row segments.
fn build_haystack_segments(
    rows: &[&[Cell]],
    segments: &[RowSegment],
    row_claimed: Option<&[Vec<bool>]>,
    ignore_osc8: bool,
) -> (String, Vec<Span>, Vec<bool>) {
    let mut hay = String::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut claimed: Vec<bool> = Vec::new();
    for seg in segments {
        let Some(row) = rows.get(seg.row) else {
            continue;
        };
        if row.is_empty() || seg.col_start > seg.col_end {
            continue;
        }
        let end = seg.col_end.min(row.len() - 1);
        for (offset, cell) in row[seg.col_start..=end].iter().enumerate() {
            let col = seg.col_start + offset;
            if cell.width == 0 {
                continue;
            }
            let start = hay.len();
            hay.push(cell.ch);
            if let Some(extra) = cell.extra.as_deref() {
                hay.push_str(extra);
            }
            let len = hay.len() - start;
            if len > 0 {
                let pre_claimed = (!ignore_osc8 && cell.hyperlink.is_some())
                    || row_claimed.is_some_and(|rc| {
                        rc.get(seg.row)
                            .and_then(|r| r.get(col))
                            .copied()
                            .unwrap_or(false)
                    });
                spans.push(Span {
                    start,
                    len,
                    row: seg.row,
                    col,
                    width: cell.width,
                });
                claimed.push(pre_claimed);
            }
        }
    }
    (hay, spans, claimed)
}

/// Unicode Box Drawing (`U+2500..=U+257F`) and Block Elements (`U+2580..=U+259F`):
/// TUI pane borders and frames (`│`, `┃`, `║`, `▏`, `▕`, `─`, `╭`, `╯`, …)
/// never belong inside a plain-text URL or unquoted local path.
fn is_box_or_block_char(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259F}')
}

/// Vertical pane / frame border and scrollbar glyphs used by tmux, vim splits,
/// opencode, ratatui, rich, and lipgloss.
fn is_vertical_border(c: char) -> bool {
    matches!(
        c,
        '│' | '┃'
            | '║'
            | '┆'
            | '┇'
            | '┊'
            | '┋'
            | '╎'
            | '╏'
            | '▏'
            | '▎'
            | '▍'
            | '▌'
            | '▋'
            | '▊'
            | '▉'
            | '█'
            | '▐'
            | '▕'
            | '░'
            | '▒'
            | '▓'
    )
}

fn is_vertical_border_cell(cell: &Cell) -> bool {
    cell.width == 1 && cell.extra.is_none() && is_vertical_border(cell.ch)
}

fn is_blank_cell(cell: &Cell) -> bool {
    cell.width == 1 && cell.ch == ' ' && cell.extra.is_none()
}

/// A URL continues while the char is not whitespace/control, not a box/block
/// border, and not one of the delimiters that commonly wrap URLs in prose
/// (`<https://x>`).
fn is_url_char(c: char) -> bool {
    !c.is_whitespace()
        && !c.is_control()
        && !matches!(c, '<' | '>' | '"' | '`')
        && !is_box_or_block_char(c)
}

/// Trim trailing sentence punctuation and unbalanced closing brackets:
/// `(https://x.y).` -> `https://x.y`, `https://x.y/a(b)` stays whole.
pub fn trim_url(url: &str) -> &str {
    let mut s = url;
    loop {
        let before = s;
        s = s.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'']);
        while let Some(last) = s.chars().last() {
            let opener = match last {
                ')' => '(',
                ']' => '[',
                '}' => '{',
                _ => break,
            };
            let closes = s.chars().filter(|&c| c == last).count();
            let opens = s.chars().filter(|&c| c == opener).count();
            if closes > opens {
                s = &s[..s.len() - last.len_utf8()];
            } else {
                break;
            }
        }
        if s == before {
            return s;
        }
    }
}

/// True when `host` (the authority of a `file://host/path` or `OSC 7` URI)
/// refers to the local machine: empty, `localhost`, or matching `local_host`
/// (case-insensitive, allowing macOS `.local` short-name equivalence).
pub fn is_local_file_host(host: &str, local_host: Option<&str>) -> bool {
    if host.is_empty() {
        return true;
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.is_empty() || host.starts_with('.') {
        return false;
    }
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let Some(local) = local_host.map(|h| h.strip_suffix('.').unwrap_or(h)) else {
        return false;
    };
    if local.is_empty() || local.starts_with('.') {
        return false;
    }
    if host.eq_ignore_ascii_case(local) {
        return true;
    }
    if let Some(short) = strip_dot_local(local)
        && host.eq_ignore_ascii_case(short)
    {
        return true;
    }
    if let Some(short) = strip_dot_local(host)
        && local.eq_ignore_ascii_case(short)
    {
        return true;
    }
    false
}

/// Strip a trailing `.local` suffix (case-insensitive) when the prefix is
/// non-empty.
fn strip_dot_local(host: &str) -> Option<&str> {
    if host.len() <= 6 {
        return None;
    }
    let split = host.len() - 6;
    if host.is_char_boundary(split) && host[split..].eq_ignore_ascii_case(".local") {
        let prefix = &host[..split];
        (!prefix.is_empty()).then_some(prefix)
    } else {
        None
    }
}

/// Decode `%XX` escapes in a `file://` path. Rejects invalid UTF-8 and any
/// ASCII control byte (including NUL `0x00`).
fn percent_decode_path(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            let byte = (hi * 16 + lo) as u8;
            if byte < 0x20 || byte == 0x7F {
                return None;
            }
            out.push(byte);
            i += 3;
            continue;
        }
        let byte = bytes[i];
        if byte < 0x20 || byte == 0x7F {
            return None;
        }
        out.push(byte);
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// Parse an optional `#L42`, `#L42C10`, `#L42:10`, `#42`, or `#42:10` fragment.
fn parse_fragment_location(fragment: &str) -> (Option<u32>, Option<u32>) {
    let f = fragment.strip_prefix(['L', 'l']).unwrap_or(fragment);
    if let Some((line_s, col_s)) = f
        .split_once(['C', 'c', ':'])
        .filter(|(a, b)| !a.is_empty() && !b.is_empty())
        && let (Some(line), Some(col)) = (parse_pos_u32(line_s), parse_pos_u32(col_s))
    {
        return (Some(line), Some(col));
    }
    if let Some(line) = parse_pos_u32(f) {
        return (Some(line), None);
    }
    (None, None)
}

fn parse_pos_u32(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = s.parse::<u32>().ok()?;
    (n > 0).then_some(n)
}

/// True when `s` starts with a Windows drive prefix (`C:\...` or `C:/...`).
fn is_windows_drive_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

/// Remove redundant `.` components without altering symlink semantics of `..`.
fn clean_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        if comp != Component::CurDir {
            out.push(comp.as_os_str());
        }
    }
    if out.as_os_str().is_empty() {
        path.to_path_buf()
    } else {
        out
    }
}

/// Parse a local `file://` URI into a [`FileTarget`], enforcing the local-host
/// allowlist, percent-decoding, control/NUL rejection, and length bounds.
/// Does not touch the filesystem (see [`resolve_file_uri_with_probe`]).
pub fn parse_file_uri(
    uri: &str,
    local_host: Option<&str>,
    platform: Platform,
) -> Option<FileTarget> {
    let trimmed = uri.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URI_CHARS || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    if trimmed.len() < 7 || !trimmed[..7].eq_ignore_ascii_case("file://") {
        return None;
    }
    let rest = &trimmed[7..];
    let slash = rest.find('/')?;
    let host = &rest[..slash];
    if !is_local_file_host(host, local_host) {
        return None;
    }
    let path_and_tail = &rest[slash..];
    let (without_frag, fragment) = match path_and_tail.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (path_and_tail, None),
    };
    let raw_path = match without_frag.split_once('?') {
        Some((p, _)) => p,
        None => without_frag,
    };
    let mut decoded = percent_decode_path(raw_path)?;
    if decoded.is_empty() || decoded.len() > MAX_URI_CHARS {
        return None;
    }
    if platform == Platform::Windows {
        if decoded.len() > 3
            && decoded.as_bytes()[0] == b'/'
            && decoded.as_bytes()[1].is_ascii_alphabetic()
            && decoded.as_bytes()[2] == b':'
            && matches!(decoded.as_bytes()[3], b'/' | b'\\')
        {
            decoded.remove(0);
        }
        if decoded.starts_with("\\\\") || decoded.starts_with("//") {
            return None;
        }
        if !is_windows_drive_path(&decoded) {
            return None;
        }
    } else if !decoded.starts_with('/') || decoded.starts_with("//") {
        return None;
    }
    let (line, col) = fragment.map_or((None, None), parse_fragment_location);
    Some(FileTarget {
        path: clean_path(Path::new(&decoded)),
        line,
        col,
    })
}

/// Parse a `file://` URI and confirm its resolved path exists locally.
/// Also tolerates trailing `:line[:col]` inside the path when the literal
/// path does not exist (e.g. `file:///path/foo.rs:42:10`).
fn resolve_file_uri_with_prober<F: FnMut(&Path) -> bool>(
    uri: &str,
    local_host: Option<&str>,
    platform: Platform,
    prober: &mut ProbeCache<F>,
) -> Option<FileTarget> {
    let target = parse_file_uri(uri, local_host, platform)?;
    if prober.exists(&target.path) {
        return Some(target);
    }
    if target.line.is_none()
        && let Some(raw) = target.path.to_str()
    {
        let (stripped, line, col) = parse_location_suffix(raw, platform);
        if line.is_some() {
            let candidate = clean_path(Path::new(stripped));
            if prober.exists(&candidate) {
                return Some(FileTarget {
                    path: candidate,
                    line,
                    col,
                });
            }
        }
    }
    None
}

/// Resolve an `OSC 8` hyperlink URI using the active [`LinkContext`].
pub fn resolve_osc8_uri(uri: &str, ctx: &LinkContext<'_>) -> Option<LinkTarget> {
    let mut prober = ProbeCache::new(fs_path_exists, MAX_PATH_PROBES);
    resolve_osc8_uri_with_prober(uri, ctx, &mut prober)
}

fn resolve_osc8_uri_with_prober<F: FnMut(&Path) -> bool>(
    uri: &str,
    ctx: &LinkContext<'_>,
    prober: &mut ProbeCache<F>,
) -> Option<LinkTarget> {
    if let Some(clean) = sanitize_uri(uri) {
        return Some(LinkTarget::Url(clean));
    }
    if ctx.open_files {
        return resolve_file_uri_with_prober(uri, ctx.local_host, ctx.platform, prober)
            .map(LinkTarget::File);
    }
    None
}

/// Detect plain-text web URLs on one visual row, in reading order.
pub fn detect_urls(row: &[Cell]) -> Vec<LinkSpan> {
    if row.is_empty() {
        return Vec::new();
    }
    let rows = [row];
    let segs = [RowSegment {
        row: 0,
        col_start: 0,
        col_end: row.len() - 1,
    }];
    let (hay, spans, mut claimed) = build_haystack_segments(&rows, &segs, None, true);
    if hay.is_empty() {
        return Vec::new();
    }
    let mut prober = ProbeCache::new(|_| false, 0);
    let mut links = Vec::new();
    scan_urls_in_haystack(
        &hay,
        &spans,
        &mut claimed,
        &LinkContext::web_only(true),
        &mut prober,
        &mut links,
    );
    links
        .into_iter()
        .filter_map(|l| {
            let s = l.spans.first()?;
            Some(LinkSpan {
                start: s.start,
                end: s.end,
            })
        })
        .collect()
}

/// Detect plain-text URLs and local paths on one visual row, skipping cells
/// already owned by an `OSC 8` hyperlink.
#[cfg_attr(not(test), allow(dead_code))]
pub fn detect_links_in_row(row: &[Cell], ctx: &LinkContext<'_>) -> Vec<DetectedLink> {
    let mut prober = ProbeCache::new(fs_path_exists, MAX_PATH_PROBES);
    detect_links_in_row_with_prober(row, ctx, &mut prober)
}

#[cfg_attr(not(test), allow(dead_code))]
fn detect_links_in_row_with_prober<F: FnMut(&Path) -> bool>(
    row: &[Cell],
    ctx: &LinkContext<'_>,
    prober: &mut ProbeCache<F>,
) -> Vec<DetectedLink> {
    if row.is_empty() || (!ctx.detect_urls && !(ctx.open_files && ctx.detect_paths)) {
        return Vec::new();
    }
    let rows = [row];
    let segs = [RowSegment {
        row: 0,
        col_start: 0,
        col_end: row.len() - 1,
    }];
    let mut multi = Vec::new();
    detect_links_in_segments(&rows, &segs, None, ctx, prober, &mut multi);
    let mut out: Vec<DetectedLink> = multi
        .into_iter()
        .filter_map(|link| {
            let s = link.spans.first()?;
            Some(DetectedLink {
                span: LinkSpan {
                    start: s.start,
                    end: s.end,
                },
                target: link.target,
            })
        })
        .collect();
    out.sort_unstable_by_key(|link| (link.span.start, link.span.end));
    out
}

fn detect_links_in_segments<F: FnMut(&Path) -> bool>(
    rows: &[&[Cell]],
    segments: &[RowSegment],
    row_claimed: Option<&[Vec<bool>]>,
    ctx: &LinkContext<'_>,
    prober: &mut ProbeCache<F>,
    out: &mut Vec<MultiDetectedLink>,
) {
    if segments.is_empty() || (!ctx.detect_urls && !(ctx.open_files && ctx.detect_paths)) {
        return;
    }
    let (hay, spans, mut claimed) = build_haystack_segments(rows, segments, row_claimed, false);
    if hay.is_empty() {
        return;
    }
    if ctx.detect_urls {
        scan_urls_in_haystack(&hay, &spans, &mut claimed, ctx, prober, out);
    }
    if ctx.open_files && ctx.detect_paths {
        scan_paths_in_haystack(&hay, &spans, &mut claimed, ctx, prober, out);
    }
}

fn scan_urls_in_haystack<F: FnMut(&Path) -> bool>(
    hay: &str,
    spans: &[Span],
    claimed: &mut [bool],
    ctx: &LinkContext<'_>,
    prober: &mut ProbeCache<F>,
    out: &mut Vec<MultiDetectedLink>,
) {
    let prefixes: &[&str] = if ctx.open_files {
        &ALL_URL_PREFIXES
    } else {
        &WEB_PREFIXES
    };
    let lower = hay.to_ascii_lowercase();
    let mut from = 0;
    while from < lower.len() {
        let Some((at, prefix)) = find_prefix(&lower, from, prefixes) else {
            break;
        };
        // Word boundary: `xhttps://` / `awww.foo` are not links.
        let boundary = at == 0
            || lower[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_ascii_alphanumeric());
        let start = at;
        let mut end = at + prefix.len();
        // How far the scan resumes: past the whole matched URL on success,
        // else past this prefix, so nested prefixes (`https://www.x`) never
        // produce overlapping second matches.
        let mut resume = at + prefix.len();
        if boundary {
            for (off, c) in hay[end..].char_indices() {
                if !is_url_char(c) {
                    break;
                }
                end = start + prefix.len() + off + c.len_utf8();
            }
            let candidate = &hay[start..end];
            let trimmed = trim_url(candidate);
            // Require content after the prefix (`www.` alone / `http://`).
            if trimmed.len() > prefix.len() {
                let target = if prefix == "file://" {
                    resolve_file_uri_with_prober(trimmed, ctx.local_host, ctx.platform, prober)
                        .map(LinkTarget::File)
                } else {
                    Some(LinkTarget::Url(normalize_url(trimmed)))
                };
                if let Some(target) = target {
                    if let Some((first, last)) = span_index_range(spans, start, trimmed.len())
                        && spans_unclaimed(claimed, first, last)
                    {
                        claim_spans(claimed, first, last);
                        out.push(MultiDetectedLink {
                            spans: collect_row_spans(spans, first, last),
                            target,
                        });
                    }
                    resume = start + trimmed.len();
                }
            }
        }
        from = resume.max(from + 1);
    }
}

/// Earliest known prefix at or after `from`.
fn find_prefix<'a>(hay: &str, from: usize, prefixes: &[&'a str]) -> Option<(usize, &'a str)> {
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

fn is_hard_path_delim(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(c, '<' | '>' | '"' | '\'' | '`' | '|' | ';')
        || is_box_or_block_char(c)
}

/// Scan unclaimed text on a row or logical line for local absolute and relative
/// file paths.
fn scan_paths_in_haystack<F: FnMut(&Path) -> bool>(
    hay: &str,
    spans: &[Span],
    claimed: &mut [bool],
    ctx: &LinkContext<'_>,
    prober: &mut ProbeCache<F>,
    out: &mut Vec<MultiDetectedLink>,
) {
    let mut pos = 0;
    while pos < hay.len() {
        let Some(ch) = hay[pos..].chars().next() else {
            break;
        };
        if ch.is_whitespace() || ch.is_control() {
            pos += ch.len_utf8();
            continue;
        }
        // Quoted path (supports spaces, e.g. `"/Users/me/My Notes.md"`).
        if matches!(ch, '"' | '\'') {
            let inner_start = pos + 1;
            if let Some(rel_close) = hay[inner_start..].find(ch) {
                let inner_end = inner_start + rel_close;
                let inner = &hay[inner_start..inner_end];
                if !inner.is_empty()
                    && inner.len() <= MAX_URI_CHARS
                    && !inner.chars().any(char::is_control)
                    && starts_like_explicit_path(inner, ctx.platform)
                    && let Some(target) = try_resolve_path_slice(inner, ctx, prober)
                {
                    if let Some((first, last)) = span_index_range(spans, inner_start, inner.len())
                        && spans_unclaimed(claimed, first, last)
                    {
                        claim_spans(claimed, first, last);
                        out.push(MultiDetectedLink {
                            spans: collect_row_spans(spans, first, last),
                            target: LinkTarget::File(target),
                        });
                    }
                    pos = inner_end + 1;
                    continue;
                }
            }
            // Did not resolve as a whole quoted path: step past the opening
            // quote so tokens inside prose quotes still get scanned normally.
            pos += 1;
            continue;
        }
        if is_hard_path_delim(ch) {
            pos += ch.len_utf8();
            continue;
        }
        let token_start = pos;
        let mut token_end = pos;
        for (off, c) in hay[pos..].char_indices() {
            if is_hard_path_delim(c) {
                break;
            }
            token_end = pos + off + c.len_utf8();
        }
        pos = token_end.max(pos + ch.len_utf8());
        if token_end > token_start {
            scan_path_token(
                &hay[token_start..token_end],
                token_start,
                spans,
                claimed,
                ctx,
                prober,
                out,
            );
        }
    }
}

fn starts_like_explicit_path(s: &str, platform: Platform) -> bool {
    if s.starts_with("//") || s.starts_with("\\\\") {
        return false;
    }
    s.starts_with('/')
        || s.starts_with("~/")
        || s.starts_with("./")
        || s.starts_with("../")
        || (platform == Platform::Windows
            && (is_windows_drive_path(s)
                || s.starts_with("~\\")
                || s.starts_with(".\\")
                || s.starts_with("..\\")))
}

/// Trim surrounding wrappers (`(foo)`, `[foo]`) and trailing prose
/// punctuation (`.`, `,`, `!`, `?`, `:`, unbalanced closing brackets),
/// returning the relative `(start, end)` byte range inside `raw`.
fn trim_path_token(raw: &str) -> (usize, usize) {
    let mut start = 0;
    let mut end = raw.len();
    while start < end {
        let ch = raw[start..end].chars().next().unwrap();
        if matches!(ch, '(' | '[' | '{') {
            start += ch.len_utf8();
        } else {
            break;
        }
    }
    loop {
        let before = end;
        let s = &raw[start..end];
        let trimmed = s.trim_end_matches(['.', ',', '!', '?', ':']);
        end = start + trimmed.len();
        while start < end {
            let s = &raw[start..end];
            let Some(last) = s.chars().last() else {
                break;
            };
            let opener = match last {
                ')' => '(',
                ']' => '[',
                '}' => '{',
                _ => break,
            };
            let closes = s.chars().filter(|&c| c == last).count();
            let opens = s.chars().filter(|&c| c == opener).count();
            if closes > opens {
                end -= last.len_utf8();
            } else {
                break;
            }
        }
        if end == before {
            break;
        }
    }
    (start, end)
}

/// Scan one whitespace-delimited token for one or more local paths, handling
/// `key=path` flags and `:`-separated path lists (`PATH`, `error:file:42`).
fn scan_path_token<F: FnMut(&Path) -> bool>(
    raw: &str,
    base_offset: usize,
    spans: &[Span],
    claimed: &mut [bool],
    ctx: &LinkContext<'_>,
    prober: &mut ProbeCache<F>,
    out: &mut Vec<MultiDetectedLink>,
) {
    let (rel_start, rel_end) = trim_path_token(raw);
    if rel_start >= rel_end {
        return;
    }
    let trimmed = &raw[rel_start..rel_end];
    let offset = base_offset + rel_start;

    // 1. Try the whole trimmed token first (`src/links.rs:42:10`, `/etc/hosts`).
    if let Some(target) = try_resolve_path_slice(trimmed, ctx, prober) {
        emit_file_span(offset, trimmed.len(), target, spans, claimed, out);
        return;
    }

    // 2. Flag value after `=` (`--config=/Users/me/config.toml`, `FILE=src/links.rs:10`).
    if let Some(eq) = trimmed.find('=') {
        let rhs_start = eq + 1;
        if rhs_start < trimmed.len() {
            scan_path_token(
                &trimmed[rhs_start..],
                offset + rhs_start,
                spans,
                claimed,
                ctx,
                prober,
                out,
            );
            return;
        }
    }

    // 3. Colon-separated segments (`error:src/links.rs:42:10`, `/usr/local/bin:/usr/bin`).
    if trimmed.contains(':') {
        let parts = split_colon_segments(trimmed, ctx.platform);
        if parts.len() > 1 {
            let mut i = 0;
            while i < parts.len() {
                let (seg_start, seg_end) = parts[i];
                // Try attaching `:line:col` or `:line` from the following segments.
                if i + 2 < parts.len()
                    && parse_pos_u32(&trimmed[parts[i + 1].0..parts[i + 1].1]).is_some()
                    && parse_pos_u32(&trimmed[parts[i + 2].0..parts[i + 2].1]).is_some()
                {
                    let combined = &trimmed[seg_start..parts[i + 2].1];
                    if let Some(target) = try_resolve_path_slice(combined, ctx, prober) {
                        emit_file_span(
                            offset + seg_start,
                            combined.len(),
                            target,
                            spans,
                            claimed,
                            out,
                        );
                        i += 3;
                        continue;
                    }
                }
                if i + 1 < parts.len()
                    && parse_pos_u32(&trimmed[parts[i + 1].0..parts[i + 1].1]).is_some()
                {
                    let combined = &trimmed[seg_start..parts[i + 1].1];
                    if let Some(target) = try_resolve_path_slice(combined, ctx, prober) {
                        emit_file_span(
                            offset + seg_start,
                            combined.len(),
                            target,
                            spans,
                            claimed,
                            out,
                        );
                        i += 2;
                        continue;
                    }
                }
                let seg = &trimmed[seg_start..seg_end];
                let (s0, s1) = trim_path_token(seg);
                if s0 < s1 {
                    let sub = &seg[s0..s1];
                    if let Some(target) = try_resolve_path_slice(sub, ctx, prober) {
                        emit_file_span(
                            offset + seg_start + s0,
                            sub.len(),
                            target,
                            spans,
                            claimed,
                            out,
                        );
                    }
                }
                i += 1;
            }
        }
    }
}

/// Split `s` on `:` into `(start, end)` byte ranges without breaking a Windows
/// drive prefix (`C:\...` or `C:/...`).
fn split_colon_segments(s: &str, platform: Platform) -> Vec<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut parts = Vec::new();
    let mut seg_start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b':' {
            let is_win_drive = platform == Platform::Windows
                && i == seg_start + 1
                && bytes[seg_start].is_ascii_alphabetic()
                && bytes.get(i + 1).is_some_and(|&b| b == b'\\' || b == b'/');
            if !is_win_drive {
                parts.push((seg_start, i));
                seg_start = i + 1;
            }
        }
        i += 1;
    }
    parts.push((seg_start, bytes.len()));
    parts
}

fn emit_file_span(
    byte_start: usize,
    byte_len: usize,
    target: FileTarget,
    spans: &[Span],
    claimed: &mut [bool],
    out: &mut Vec<MultiDetectedLink>,
) {
    if let Some((first, last)) = span_index_range(spans, byte_start, byte_len)
        && spans_unclaimed(claimed, first, last)
    {
        claim_spans(claimed, first, last);
        out.push(MultiDetectedLink {
            spans: collect_row_spans(spans, first, last),
            target: LinkTarget::File(target),
        });
    }
}

/// Parse an optional trailing location suffix: `:line:col`, `:line`,
/// `(line,col)`, or `(line)`.
pub fn parse_location_suffix(token: &str, platform: Platform) -> (&str, Option<u32>, Option<u32>) {
    // Style 1: `path(line,col)` or `path(line)` (TypeScript, C#, MSVC).
    if let Some(without_close) = token.strip_suffix(')')
        && let Some(open) = without_close.rfind('(')
        && open > 0
    {
        let inside = &without_close[open + 1..];
        let base = &without_close[..open];
        if let Some((l_s, c_s)) = inside.split_once(',') {
            if let (Some(line), Some(col)) = (parse_pos_u32(l_s), parse_pos_u32(c_s)) {
                return (base, Some(line), Some(col));
            }
        } else if let Some(line) = parse_pos_u32(inside) {
            return (base, Some(line), None);
        }
    }

    // Style 2: `path:line:col` or `path:line` (rustc, cargo, ripgrep, gcc).
    if let Some((prefix, last)) = token.rsplit_once(':')
        && !prefix.is_empty()
        && let Some(num_last) = parse_pos_u32(last)
    {
        let drive_colon = platform == Platform::Windows
            && prefix.len() == 1
            && prefix.as_bytes()[0].is_ascii_alphabetic();
        if !drive_colon {
            if let Some((base, mid)) = prefix.rsplit_once(':')
                && !base.is_empty()
                && let Some(num_mid) = parse_pos_u32(mid)
            {
                let base_drive = platform == Platform::Windows
                    && base.len() == 1
                    && base.as_bytes()[0].is_ascii_alphabetic();
                if !base_drive {
                    return (base, Some(num_mid), Some(num_last));
                }
            }
            return (prefix, Some(num_last), None);
        }
    }

    (token, None, None)
}

/// Cheap syntactic filter before probing the filesystem. Prevents English
/// words, version numbers, IP addresses, and comment markers from hitting
/// `stat()` or lighting up prose.
fn looks_like_path_candidate(raw: &str, platform: Platform) -> bool {
    if raw.is_empty()
        || raw.len() > MAX_URI_CHARS
        || raw.chars().any(char::is_control)
        || matches!(raw, "/" | "." | "..")
        || raw.starts_with("//")
        || raw.starts_with("\\\\")
        || raw.contains("://")
    {
        return false;
    }
    if raw.starts_with('/') {
        return raw.bytes().any(|b| b != b'/');
    }
    if platform == Platform::Windows && is_windows_drive_path(raw) {
        return true;
    }
    if raw.starts_with("~/") && raw.len() > 2 {
        return true;
    }
    if platform == Platform::Windows && raw.starts_with("~\\") && raw.len() > 2 {
        return true;
    }
    if (raw.starts_with("./") && raw.len() > 2) || (raw.starts_with("../") && raw.len() > 3) {
        return true;
    }
    if platform == Platform::Windows
        && ((raw.starts_with(".\\") && raw.len() > 2) || (raw.starts_with("..\\") && raw.len() > 3))
    {
        return true;
    }
    if raw.contains('/') {
        return raw.bytes().any(|b| b != b'/');
    }
    if platform == Platform::Windows && raw.contains('\\') {
        return raw.bytes().any(|b| b != b'\\');
    }
    // Single-component dotfile (`.gitignore`, `.env`).
    if let Some(rest) = raw.strip_prefix('.') {
        return !rest.is_empty()
            && !rest.starts_with('.')
            && rest
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
            && rest.bytes().any(|b| b.is_ascii_alphanumeric());
    }
    // Single-component filename with an alphabetic extension (`Cargo.toml`,
    // `README.md`, `video.mp4`), rejecting numeric tokens (`v1.2.3`, `127.0.0.1`).
    if let Some((stem, ext)) = raw.rsplit_once('.') {
        return !stem.is_empty()
            && stem.chars().any(|c| c.is_ascii_alphanumeric())
            && !ext.is_empty()
            && ext.len() <= 16
            && ext.bytes().all(|b| b.is_ascii_alphanumeric())
            && ext.bytes().any(|b| b.is_ascii_alphabetic());
    }
    false
}

/// Resolve one trimmed candidate slice (possibly with `:line[:col]` or
/// `(line,col)` suffix) against `ctx` and verify it exists via `prober`.
fn try_resolve_path_slice<F: FnMut(&Path) -> bool>(
    token: &str,
    ctx: &LinkContext<'_>,
    prober: &mut ProbeCache<F>,
) -> Option<FileTarget> {
    let (stripped, line, col) = parse_location_suffix(token, ctx.platform);
    // When a location suffix is present, check the stripped path first (1 stat
    // for the common compiler/grep case); fall back to the literal token only
    // if the stripped path does not exist (handles literal `foo:42` filenames).
    if line.is_some()
        && let Some(path) = resolve_candidate_path(stripped, ctx, prober)
    {
        return Some(FileTarget { path, line, col });
    }
    resolve_candidate_path(token, ctx, prober).map(|path| FileTarget {
        path,
        line: None,
        col: None,
    })
}

/// Expand a candidate path (`~`, absolute, or relative to `ctx.cwd`), check
/// existence via `prober`, and fall back to stripping a `git diff` `a/`/`b/`
/// prefix when the literal path does not exist.
fn resolve_candidate_path<F: FnMut(&Path) -> bool>(
    raw: &str,
    ctx: &LinkContext<'_>,
    prober: &mut ProbeCache<F>,
) -> Option<PathBuf> {
    if !looks_like_path_candidate(raw, ctx.platform) {
        return None;
    }
    let resolved = expand_path(raw, ctx)?;
    if prober.exists(&resolved) {
        return Some(clean_path(&resolved));
    }
    // `git diff` prefixes paths with `a/` and `b/`. Check literal first so a
    // real `a/` or `b/` directory always wins.
    if let Some(rest) = raw.strip_prefix("a/").or_else(|| raw.strip_prefix("b/"))
        && !rest.is_empty()
        && let Some(cwd) = ctx.cwd
    {
        let alt = PathBuf::from(cwd).join(rest);
        if prober.exists(&alt) {
            return Some(clean_path(&alt));
        }
    }
    None
}

fn expand_path(raw: &str, ctx: &LinkContext<'_>) -> Option<PathBuf> {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| {
        (ctx.platform == Platform::Windows)
            .then(|| raw.strip_prefix("~\\"))
            .flatten()
    }) {
        let home = ctx.home.filter(|h| !h.is_empty())?;
        return Some(PathBuf::from(home).join(rest));
    }
    if raw.starts_with('/') || (ctx.platform == Platform::Windows && is_windows_drive_path(raw)) {
        return Some(PathBuf::from(raw));
    }
    let cwd = ctx.cwd.filter(|c| !c.is_empty())?;
    Some(PathBuf::from(cwd).join(raw))
}

fn spans_unclaimed(claimed: &[bool], first: usize, last: usize) -> bool {
    claimed
        .get(first..=last)
        .is_some_and(|slice| slice.iter().all(|&c| !c))
}

fn claim_spans(claimed: &mut [bool], first: usize, last: usize) {
    if let Some(slice) = claimed.get_mut(first..=last) {
        slice.fill(true);
    }
}

/// Map a byte range `[start, start + len)` to inclusive indices in `spans`.
fn span_index_range(spans: &[Span], start: usize, len: usize) -> Option<(usize, usize)> {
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
fn collect_row_spans(spans: &[Span], first: usize, last: usize) -> Vec<RowLinkSpan> {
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

/// Shared horizontal content bounds `[raw_left, raw_right]` (inclusive) for a
/// TUI pane across two adjacent visual rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PaneBounds {
    raw_left: usize,
    raw_right: usize,
    framed: bool,
    right_framed: bool,
}

#[derive(Clone, Copy, Debug)]
struct PaneGeometry {
    first_a: usize,
    last_a: usize,
    token_start_a: usize,
    first_b: usize,
}

#[derive(Clone, Copy, Debug)]
struct PaneStep {
    a_end: usize,
    b_start: usize,
}

fn is_matched_bg_boundary(row_a: &[Cell], row_b: &[Cell], x: usize) -> bool {
    if x == 0 || x >= row_a.len() || x >= row_b.len() {
        return false;
    }
    let left_same = row_a[x - 1].bg == row_b[x - 1].bg;
    let right_same = row_a[x].bg == row_b[x].bg;
    let edge_changes = row_a[x - 1].bg != row_a[x].bg;
    if !(left_same && right_same && edge_changes) {
        return false;
    }
    // Require margin/padding spaces on at least one side of the bg transition
    // so mid-word syntax highlighting on matching columns never splits a pane.
    (is_blank_cell(&row_a[x - 1]) && is_blank_cell(&row_b[x - 1]))
        || (is_blank_cell(&row_a[x]) && is_blank_cell(&row_b[x]))
}

fn is_right_scrollbar_edge(row_a: &[Cell], row_b: &[Cell], x: usize, cols: usize) -> bool {
    cols >= 2
        && x + 1 == cols
        && ((is_vertical_border_cell(&row_a[x]) && is_blank_cell(&row_b[x]))
            || (is_blank_cell(&row_a[x]) && is_vertical_border_cell(&row_b[x])))
}

/// Partition `0..cols` into horizontal panes shared by `row_a` and `row_b`,
/// separated by matched vertical border glyphs, right-edge TUI scrollbars, or
/// matched card/sidebar background transitions.
fn shared_panes(row_a: &[Cell], row_b: &[Cell]) -> Vec<PaneBounds> {
    let cols = row_a.len().min(row_b.len());
    if cols == 0 {
        return Vec::new();
    }
    let mut panes = Vec::new();
    let mut coarse_start = 0usize;
    let mut x = 0usize;
    while x <= cols {
        let at_sep = x == cols
            || (is_vertical_border_cell(&row_a[x]) && is_vertical_border_cell(&row_b[x]))
            || is_right_scrollbar_edge(row_a, row_b, x, cols);
        if at_sep {
            if coarse_start < x {
                let coarse_end = x - 1;
                let mut sub_start = coarse_start;
                for col in (coarse_start + 1)..=coarse_end {
                    if is_matched_bg_boundary(row_a, row_b, col) {
                        let sub_end = col - 1;
                        panes.push(PaneBounds {
                            raw_left: sub_start,
                            raw_right: sub_end,
                            framed: sub_start > 0 || sub_end + 1 < cols,
                            right_framed: sub_end + 1 < cols,
                        });
                        sub_start = col;
                    }
                }
                panes.push(PaneBounds {
                    raw_left: sub_start,
                    raw_right: coarse_end,
                    framed: sub_start > 0 || coarse_end + 1 < cols,
                    right_framed: coarse_end + 1 < cols,
                });
            }
            coarse_start = x + 1;
        }
        x += 1;
    }
    panes
}

fn pane_frame_matches(row_a: &[Cell], row_b: &[Cell], pane: PaneBounds) -> bool {
    let cols = row_a.len().min(row_b.len());
    if pane.raw_right >= cols || pane.raw_left > pane.raw_right {
        return false;
    }
    if row_b[pane.raw_left..=pane.raw_right]
        .iter()
        .any(is_vertical_border_cell)
    {
        return false;
    }
    if pane.raw_left > 0 {
        let sep = pane.raw_left - 1;
        let ok = (is_vertical_border_cell(&row_a[sep]) && is_vertical_border_cell(&row_b[sep]))
            || is_matched_bg_boundary(row_a, row_b, pane.raw_left);
        if !ok {
            return false;
        }
    }
    if pane.raw_right + 1 < cols {
        let sep = pane.raw_right + 1;
        let ok = (is_vertical_border_cell(&row_a[sep]) && is_vertical_border_cell(&row_b[sep]))
            || is_right_scrollbar_edge(row_a, row_b, sep, cols)
            || (sep + 1 == cols && is_blank_cell(&row_a[sep]) && is_blank_cell(&row_b[sep]))
            || is_matched_bg_boundary(row_a, row_b, sep);
        if !ok {
            return false;
        }
    }
    true
}

fn is_token_break_cell(cell: &Cell) -> bool {
    cell.width != 0
        && (cell.ch.is_whitespace() || cell.ch.is_control() || is_box_or_block_char(cell.ch))
}

fn collect_cluster_text(row: &[Cell], start: usize, end: usize) -> String {
    let mut s = String::new();
    for cell in &row[start..=end] {
        if cell.width == 0 {
            continue;
        }
        s.push(cell.ch);
        if let Some(extra) = cell.extra.as_deref() {
            s.push_str(extra);
        }
    }
    s
}

/// Geometry check shared between window expansion and TUI pane chaining:
/// true when `row_a` reaches the right content edge of `pane` and `row_b`
/// resumes at an aligned left column without crossing OSC 8 or delimiters.
fn pane_geometry_continues(
    row_a: &[Cell],
    row_b: &[Cell],
    pane: PaneBounds,
    is_alt: bool,
) -> Option<PaneGeometry> {
    if !pane.framed && !is_alt {
        return None;
    }
    let slice_a = row_a.get(pane.raw_left..=pane.raw_right)?;
    let slice_b = row_b.get(pane.raw_left..=pane.raw_right)?;
    let first_a = pane.raw_left + slice_a.iter().position(|c| !is_blank_cell(c))?;
    let last_a = pane.raw_left + slice_a.iter().rposition(|c| !is_blank_cell(c))?;
    let first_b = pane.raw_left + slice_b.iter().position(|c| !is_blank_cell(c))?;

    let last_lead_a = if row_a[last_a].width == 0 && last_a > pane.raw_left {
        last_a - 1
    } else {
        last_a
    };
    if row_a[last_lead_a].hyperlink.is_some() || row_b[first_b].hyperlink.is_some() {
        return None;
    }
    if !is_url_char(row_a[last_lead_a].ch) || !is_url_char(row_b[first_b].ch) {
        return None;
    }

    let mut token_start_a = last_a;
    let mut i = last_a;
    loop {
        if is_token_break_cell(&row_a[i]) {
            break;
        }
        token_start_a = i;
        if i == pane.raw_left {
            break;
        }
        i -= 1;
    }

    let left_indent_a = first_a - pane.raw_left;
    let left_indent_b = first_b - pane.raw_left;
    let right_pad = pane.raw_right - last_a;

    let aligned = left_indent_b == 0 || left_indent_b == left_indent_a || first_b == token_start_a;
    if !aligned {
        return None;
    }

    let flush = right_pad == 0
        || (right_pad == 1 && row_b[first_b].width == 2)
        || (pane.right_framed
            && right_pad <= 2
            && (right_pad == 1 || left_indent_b >= right_pad || row_b[first_b].width == 2))
        || (is_alt
            && !pane.right_framed
            && first_a >= 1
            && right_pad <= 4
            && right_pad <= first_a.saturating_add(1));
    if !flush {
        return None;
    }

    Some(PaneGeometry {
        first_a,
        last_a,
        token_start_a,
        first_b,
    })
}

fn row_could_tui_continue(row_a: &[Cell], row_b: &[Cell], is_alt: bool) -> bool {
    shared_panes(row_a, row_b)
        .into_iter()
        .any(|pane| pane_geometry_continues(row_a, row_b, pane, is_alt).is_some())
}

fn ends_with_unbalanced_closer(s: &str) -> bool {
    let Some(last) = s.chars().last() else {
        return false;
    };
    let opener = match last {
        ')' => '(',
        ']' => '[',
        '}' => '{',
        _ => return false,
    };
    let closes = s.chars().filter(|&c| c == last).count();
    let opens = s.chars().filter(|&c| c == opener).count();
    closes > opens
}

fn starts_with_url_prefix(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    ALL_URL_PREFIXES.iter().any(|p| lower.starts_with(p))
}

fn find_url_prefix_offset(s: &str, open_files: bool) -> Option<usize> {
    let prefixes: &[&str] = if open_files {
        &ALL_URL_PREFIXES
    } else {
        &WEB_PREFIXES
    };
    let lower = s.to_ascii_lowercase();
    let mut from = 0;
    while let Some((at, prefix)) = find_prefix(&lower, from, prefixes) {
        let boundary = at == 0
            || lower[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_ascii_alphanumeric());
        if boundary {
            return Some(at);
        }
        from = at + prefix.len();
    }
    None
}

fn contains_url_prefix(s: &str, open_files: bool) -> bool {
    find_url_prefix_offset(s, open_files).is_some()
}

/// True when `tail_a` ends with a word-bounded proper prefix of a known URL
/// prefix (`ht`, `https:`, `www`, …) and `head_b` completes it with content.
fn completes_split_url_prefix(tail_a: &str, head_b: &str, open_files: bool) -> bool {
    let prefixes: &[&str] = if open_files {
        &ALL_URL_PREFIXES
    } else {
        &WEB_PREFIXES
    };
    for (idx, _) in tail_a.char_indices() {
        let boundary = idx == 0
            || tail_a[..idx]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_ascii_alphanumeric());
        if !boundary {
            continue;
        }
        let suffix = &tail_a[idx..];
        for &prefix in prefixes {
            if !suffix.is_empty() && suffix.len() < prefix.len() {
                let rem = prefix.len() - suffix.len();
                if prefix[..suffix.len()].eq_ignore_ascii_case(suffix)
                    && head_b.len() > rem
                    && head_b.is_char_boundary(rem)
                    && head_b[..rem].eq_ignore_ascii_case(&prefix[suffix.len()..])
                {
                    return true;
                }
            }
        }
    }
    false
}

fn has_unclosed_explicit_path_quote(
    row_a: &[Cell],
    raw_left: usize,
    last_a: usize,
    platform: Platform,
) -> bool {
    let line = collect_cluster_text(row_a, raw_left, last_a);
    for quote in ['"', '\''] {
        let count = line.chars().filter(|&c| c == quote).count();
        if count % 2 == 1
            && let Some(pos) = line.rfind(quote)
            && starts_like_explicit_path(&line[pos + 1..], platform)
        {
            return true;
        }
    }
    false
}

fn looks_like_tui_path_start(
    row_a: &[Cell],
    raw_left: usize,
    last_a: usize,
    tail_a: &str,
    head_b: &str,
    platform: Platform,
) -> bool {
    if has_unclosed_explicit_path_quote(row_a, raw_left, last_a, platform) {
        return true;
    }
    let combined = format!("{tail_a}{head_b}");
    let (s, e) = trim_path_token(&combined);
    if s >= e {
        return false;
    }
    let trimmed = &combined[s..e];
    let check_candidate = |cand: &str| {
        let (stripped, _, _) = parse_location_suffix(cand, platform);
        looks_like_path_candidate(stripped, platform) || looks_like_path_candidate(cand, platform)
    };
    if check_candidate(trimmed) {
        return true;
    }
    if let Some((_, rhs)) = trimmed.split_once('=')
        && check_candidate(rhs)
    {
        return true;
    }
    if trimmed.contains(':') {
        for (a, b) in split_colon_segments(trimmed, platform) {
            if check_candidate(&trimmed[a..b]) {
                return true;
            }
        }
    }
    false
}

fn looks_like_tui_link_start(
    row_a: &[Cell],
    raw_left: usize,
    last_a: usize,
    tail_a: &str,
    head_b: &str,
    ctx: &LinkContext<'_>,
) -> bool {
    if ctx.detect_urls
        && (contains_url_prefix(tail_a, ctx.open_files)
            || completes_split_url_prefix(tail_a, head_b, ctx.open_files))
    {
        return true;
    }
    if ctx.open_files
        && ctx.detect_paths
        && looks_like_tui_path_start(row_a, raw_left, last_a, tail_a, head_b, ctx.platform)
    {
        return true;
    }
    false
}

fn pane_step(
    row_a: &[Cell],
    row_b: &[Cell],
    pane: PaneBounds,
    is_alt: bool,
    ctx: &LinkContext<'_>,
    already_continuing: bool,
) -> Option<PaneStep> {
    let geom = pane_geometry_continues(row_a, row_b, pane, is_alt)?;
    let tail_a = collect_cluster_text(row_a, geom.token_start_a, geom.last_a);
    let mut head_b_end = geom.first_b;
    for (offset, cell) in row_b[geom.first_b..=pane.raw_right].iter().enumerate() {
        if is_token_break_cell(cell) {
            break;
        }
        head_b_end = geom.first_b + offset;
    }
    let head_b = collect_cluster_text(row_b, geom.first_b, head_b_end);
    if tail_a.is_empty() || head_b.is_empty() {
        return None;
    }
    // Reject unbalanced closing brackets both across the whole token and
    // starting at a URL prefix so `(https://example.com/foo)` at the right
    // margin does not swallow the next line's first word.
    let url_tail = find_url_prefix_offset(&tail_a, ctx.open_files).map(|at| &tail_a[at..]);
    if ends_with_unbalanced_closer(&tail_a) || url_tail.is_some_and(ends_with_unbalanced_closer) {
        return None;
    }
    let url_connector = tail_a
        .chars()
        .last()
        .is_some_and(|c| matches!(c, '=' | '?' | '&' | '/' | '%' | ',' | '+' | ';' | ':'));
    if starts_with_url_prefix(&head_b) && !url_connector {
        return None;
    }
    let continuing_unbroken = already_continuing && geom.token_start_a == geom.first_a;
    if !continuing_unbroken
        && !looks_like_tui_link_start(row_a, pane.raw_left, geom.last_a, &tail_a, &head_b, ctx)
    {
        return None;
    }
    Some(PaneStep {
        a_end: geom.last_a,
        b_start: geom.first_b,
    })
}

fn mark_row_spans_claimed(row_claimed: &mut [Vec<bool>], spans: &[RowLinkSpan]) {
    for s in spans {
        if let Some(row) = row_claimed.get_mut(s.row)
            && let Some(slice) = row.get_mut(s.start..=s.end)
        {
            slice.fill(true);
        }
    }
}

/// Detect plain-text URLs and local paths overlapping global rows
/// `[vis_start, vis_end)` in `grid`, joining both soft-wrapped rows
/// (`RowWrap::Soft` / `RowWrap::WidePad`) and TUI/pane-wrapped rows.
///
/// Returned [`RowLinkSpan`] coordinates are in global line space. Shared by
/// [`HintView::build_with_probe`] and [`detected_link_at_in_grid_with_probe`]
/// so hover underlines, cursor feedback, and click targets always agree.
fn detect_links_in_grid_range<F: FnMut(&Path) -> bool>(
    grid: &Grid,
    vis_start: usize,
    vis_end: usize,
    ctx: &LinkContext<'_>,
    prober: &mut ProbeCache<F>,
) -> Vec<MultiDetectedLink> {
    if !ctx.detect_urls && !(ctx.open_files && ctx.detect_paths) {
        return Vec::new();
    }
    let is_alt = grid.is_alt();
    let min_global = if is_alt { grid.scrollback_len() } else { 0 };
    let max_global = grid.total_lines();
    if vis_start >= max_global || vis_start >= vis_end {
        return Vec::new();
    }
    let vis_start = vis_start.max(min_global);
    let vis_end = vis_end.min(max_global);
    if vis_start >= vis_end {
        return Vec::new();
    }

    // Expand backward into preceding wrapped rows so a link straddling the top
    // of the viewport (or clicked on row 2+) still sees its full prefix.
    let mut scan_start = vis_start;
    let mut back_rows = 0usize;
    let mut back_cols = 0usize;
    while scan_start > min_global
        && back_rows < MAX_LINK_WRAP_ROWS
        && back_cols <= MAX_URI_CHARS + 256
    {
        let Some(prev_view) = grid.global_line(scan_start - 1) else {
            break;
        };
        let include = if prev_view.wrap().is_wrapped() {
            true
        } else if let Some(curr_view) = grid.global_line(scan_start) {
            let prev_cells = prev_view.materialize();
            let curr_cells = curr_view.materialize();
            row_could_tui_continue(&prev_cells, &curr_cells, is_alt)
        } else {
            false
        };
        if !include {
            break;
        }
        back_cols += prev_view.len();
        back_rows += 1;
        scan_start -= 1;
    }

    // Expand forward into following wrapped rows so a link straddling the
    // bottom of a scrolled viewport (or clicked on row 1) sees its full suffix.
    let mut scan_end = vis_end;
    let mut fwd_rows = 0usize;
    let mut fwd_cols = 0usize;
    while scan_end < max_global && fwd_rows < MAX_LINK_WRAP_ROWS && fwd_cols <= MAX_URI_CHARS + 256
    {
        let Some(curr_view) = grid.global_line(scan_end - 1) else {
            break;
        };
        let include = if curr_view.wrap().is_wrapped() {
            true
        } else if let Some(next_view) = grid.global_line(scan_end) {
            let curr_cells = curr_view.materialize();
            let next_cells = next_view.materialize();
            row_could_tui_continue(&curr_cells, &next_cells, is_alt)
        } else {
            false
        };
        if !include {
            break;
        }
        fwd_cols += curr_view.len();
        fwd_rows += 1;
        scan_end += 1;
    }

    let window_len = scan_end - scan_start;
    let mut window_rows: Vec<Cow<'_, [Cell]>> = Vec::with_capacity(window_len);
    let mut window_wraps: Vec<RowWrap> = Vec::with_capacity(window_len);
    for g in scan_start..scan_end {
        if let Some(view) = grid.global_line(g) {
            window_wraps.push(view.wrap());
            window_rows.push(view.materialize());
        } else {
            window_wraps.push(RowWrap::None);
            window_rows.push(Cow::Borrowed(&[]));
        }
    }
    let row_slices: Vec<&[Cell]> = window_rows.iter().map(Cow::as_ref).collect();
    let mut row_claimed: Vec<Vec<bool>> = row_slices
        .iter()
        .map(|row| row.iter().map(|c| c.hyperlink.is_some()).collect())
        .collect();
    let mut in_soft_group = vec![false; window_len];
    let mut out: Vec<MultiDetectedLink> = Vec::new();

    // Pass 0 (Layer 1): exact DECAWM soft-wrapped logical lines.
    let mut i = 0;
    while i < window_len {
        if window_wraps[i].is_wrapped() {
            let mut end = i;
            while end + 1 < window_len && window_wraps[end].is_wrapped() {
                end += 1;
            }
            let mut segs = Vec::with_capacity(end - i + 1);
            for r in i..=end {
                in_soft_group[r] = true;
                let len = row_slices[r].len();
                if len == 0 {
                    continue;
                }
                let col_end = if r < end && window_wraps[r] == RowWrap::WidePad {
                    if len < 2 {
                        continue;
                    }
                    len - 2
                } else {
                    len - 1
                };
                segs.push(RowSegment {
                    row: r,
                    col_start: 0,
                    col_end,
                });
            }
            let before = out.len();
            detect_links_in_segments(
                &row_slices,
                &segs,
                Some(&row_claimed),
                ctx,
                prober,
                &mut out,
            );
            for link in &out[before..] {
                mark_row_spans_claimed(&mut row_claimed, &link.spans);
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }

    // Pass 1 (Layer 2): TUI / tmux / opencode multi-row pane continuations on
    // non-soft-wrapped rows. Keep & claim only links that actually span 2+ rows
    // so single-row detection retains full row context and failed speculative
    // path joins still fall back cleanly to single-row matches.
    for r in 0..window_len.saturating_sub(1) {
        if in_soft_group[r] || in_soft_group[r + 1] {
            continue;
        }
        let panes = shared_panes(row_slices[r], row_slices[r + 1]);
        for pane in panes {
            let Some(first_step) =
                pane_step(row_slices[r], row_slices[r + 1], pane, is_alt, ctx, false)
            else {
                continue;
            };
            if row_claimed[r]
                .get(first_step.a_end)
                .copied()
                .unwrap_or(false)
            {
                continue;
            }
            let mut segs = vec![RowSegment {
                row: r,
                col_start: pane.raw_left,
                col_end: first_step.a_end,
            }];
            let mut cur_row = r + 1;
            let mut cur_start = first_step.b_start;
            while cur_row + 1 < window_len
                && !in_soft_group[cur_row + 1]
                && segs.len() < MAX_LINK_WRAP_ROWS
                && pane_frame_matches(row_slices[cur_row], row_slices[cur_row + 1], pane)
                && let Some(next_step) = pane_step(
                    row_slices[cur_row],
                    row_slices[cur_row + 1],
                    pane,
                    is_alt,
                    ctx,
                    true,
                )
            {
                segs.push(RowSegment {
                    row: cur_row,
                    col_start: cur_start,
                    col_end: next_step.a_end,
                });
                cur_row += 1;
                cur_start = next_step.b_start;
            }
            segs.push(RowSegment {
                row: cur_row,
                col_start: cur_start,
                col_end: pane.raw_right,
            });
            let mut chain_links = Vec::new();
            detect_links_in_segments(
                &row_slices,
                &segs,
                Some(&row_claimed),
                ctx,
                prober,
                &mut chain_links,
            );
            for link in chain_links {
                if link.spans.len() >= 2 {
                    mark_row_spans_claimed(&mut row_claimed, &link.spans);
                    out.push(link);
                }
            }
        }
    }

    // Pass 2: single-row plain-text detection for all unclaimed cells on
    // non-soft-wrapped rows.
    for (r, row) in row_slices.iter().enumerate() {
        if in_soft_group[r] || row.is_empty() {
            continue;
        }
        let seg = [RowSegment {
            row: r,
            col_start: 0,
            col_end: row.len() - 1,
        }];
        let before = out.len();
        detect_links_in_segments(&row_slices, &seg, Some(&row_claimed), ctx, prober, &mut out);
        for link in &out[before..] {
            mark_row_spans_claimed(&mut row_claimed, &link.spans);
        }
    }

    // Translate window-local row indices back to global row coordinates.
    for link in &mut out {
        for span in &mut link.spans {
            span.row += scan_start;
        }
    }
    out
}

/// Text of a detected span (cluster leads only; continuations skipped).
#[cfg_attr(not(test), allow(dead_code))]
pub fn url_text(row: &[Cell], span: LinkSpan) -> String {
    row.iter()
        .take(span.end + 1)
        .skip(span.start)
        .filter(|c| c.width != 0)
        .map(|c| c.cluster())
        .collect()
}

/// The detected web URL covering `col`, if any (continuations resolve to their
/// lead). OSC 8 cells are checked by the caller first.
///
/// Scheme-less `www.` detections are normalized to `https://` so the
/// `detected_url_at -> sanitize_uri -> open_command` round-trip succeeds
/// instead of underlining a link whose click is then swallowed as rejected.
#[cfg_attr(not(test), allow(dead_code))]
pub fn detected_url_at(row: &[Cell], col: usize) -> Option<String> {
    let col = resolve_lead(row, col);
    detect_urls(row)
        .into_iter()
        .find(|s| col >= s.start && col <= s.end)
        .map(|s| normalize_url(&url_text(row, s)))
}

/// The detected plain-text URL or local path covering `col` on a single row,
/// if any (continuations resolve to their lead). `OSC 8` cells are checked by
/// the caller first and skipped here.
#[cfg_attr(not(test), allow(dead_code))]
pub fn detected_link_at(row: &[Cell], col: usize, ctx: &LinkContext<'_>) -> Option<LinkTarget> {
    let mut prober = ProbeCache::new(fs_path_exists, MAX_PATH_PROBES);
    detected_link_at_with_prober(row, col, ctx, &mut prober)
}

#[cfg_attr(not(test), allow(dead_code))]
fn detected_link_at_with_prober<F: FnMut(&Path) -> bool>(
    row: &[Cell],
    col: usize,
    ctx: &LinkContext<'_>,
    prober: &mut ProbeCache<F>,
) -> Option<LinkTarget> {
    let col = resolve_lead(row, col);
    detect_links_in_row_with_prober(row, ctx, prober)
        .into_iter()
        .find(|link| col >= link.span.start && col <= link.span.end)
        .map(|link| link.target)
}

/// The detected plain-text URL or local path covering `(global, col)` in
/// `grid`, including multi-line soft-wrapped and TUI/pane-wrapped links.
/// `OSC 8` cells are checked by the caller first and skipped here.
pub fn detected_link_at_in_grid(
    grid: &Grid,
    global: usize,
    col: usize,
    ctx: &LinkContext<'_>,
) -> Option<LinkTarget> {
    detected_link_at_in_grid_with_probe(grid, global, col, ctx, fs_path_exists)
}

/// [`detected_link_at_in_grid`] with an explicit existence probe (testable seam).
pub fn detected_link_at_in_grid_with_probe(
    grid: &Grid,
    global: usize,
    col: usize,
    ctx: &LinkContext<'_>,
    probe: impl FnMut(&Path) -> bool,
) -> Option<LinkTarget> {
    let row = grid.global_line(global)?;
    if row.len() == 0 {
        return None;
    }
    let col = resolve_lead_view(&row, col);
    let mut prober = ProbeCache::new(probe, MAX_PATH_PROBES);
    detect_links_in_grid_range(grid, global, global + 1, ctx, &mut prober)
        .into_iter()
        .find(|link| {
            link.spans
                .iter()
                .any(|s| s.row == global && col >= s.start && col <= s.end)
        })
        .map(|link| link.target)
}

/// Prepend `https://` to scheme-less `www.` detections (case-insensitive);
/// all other text passes through unchanged.
fn normalize_url(url: &str) -> String {
    if url.len() >= 4 && url[..4].eq_ignore_ascii_case("www.") {
        format!("https://{url}")
    } else {
        url.to_string()
    }
}

/// Per-row link runs in view space: OSC 8 links plus detected web URLs not
/// already covered by one. Inclusive `(x0, x1)` columns, sorted.
#[cfg_attr(not(test), allow(dead_code))]
pub fn hint_runs(row: &[Cell], with_urls: bool) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut x = 0;
    while x < row.len() {
        let Some(id) = row[x].hyperlink else {
            x += 1;
            continue;
        };
        let start = x;
        let mut end = x;
        x += 1;
        while x < row.len() && row[x].hyperlink == Some(id) {
            end = x;
            x += 1;
        }
        runs.push((start, end));
    }
    if with_urls {
        for span in detect_urls(row) {
            if row[span.start..=span.end]
                .iter()
                .any(|c| c.hyperlink.is_some())
            {
                continue;
            }
            runs.push((span.start, span.end));
        }
    }
    runs.sort_unstable();
    runs
}

/// Link/URL/path underline runs for the visible rows (row 0 = top of screen).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HintView {
    pub rows: Vec<Vec<(usize, usize)>>,
}

impl HintView {
    /// Web-only builder (no filesystem probes), retained for unit tests and
    /// callers without tab CWD context.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn build(grid: &crate::grid::Grid, detect_urls: bool) -> Self {
        Self::build_with_probe(grid, &LinkContext::web_only(detect_urls), |_| false)
    }

    /// Build visible link runs for `grid` using `ctx` (OSC 8 hyperlinks,
    /// plain-text URLs, and existing local paths). Filesystem probes are
    /// deduplicated and capped at [`MAX_PATH_PROBES`] per build.
    pub fn build_with(grid: &crate::grid::Grid, ctx: &LinkContext<'_>) -> Self {
        Self::build_with_probe(grid, ctx, fs_path_exists)
    }

    /// [`Self::build_with`] with an explicit existence probe (testable seam).
    pub fn build_with_probe(
        grid: &crate::grid::Grid,
        ctx: &LinkContext<'_>,
        probe: impl FnMut(&Path) -> bool,
    ) -> Self {
        let mut prober = ProbeCache::new(probe, MAX_PATH_PROBES);
        let mut osc8_allowed: HashMap<u16, bool> = HashMap::new();
        let vis_rows = grid.rows();
        let base = grid.scrollback_len().saturating_sub(grid.scroll_offset());
        let mut rows: Vec<Vec<(usize, usize)>> = Vec::with_capacity(vis_rows);
        for view_row in 0..vis_rows {
            let mut runs: Vec<(usize, usize)> = Vec::new();
            if let Some(row) = grid.global_line(base + view_row) {
                let cells = row.materialize();
                let mut x = 0;
                while x < cells.len() {
                    let Some(id) = cells[x].hyperlink else {
                        x += 1;
                        continue;
                    };
                    let start = x;
                    let mut end = x;
                    x += 1;
                    while x < cells.len() && cells[x].hyperlink == Some(id) {
                        end = x;
                        x += 1;
                    }
                    let openable = *osc8_allowed.entry(id).or_insert_with(|| {
                        grid.hyperlink_uri(id).is_some_and(|uri| {
                            resolve_osc8_uri_with_prober(uri, ctx, &mut prober).is_some()
                        })
                    });
                    if openable {
                        runs.push((start, end));
                    }
                }
            }
            rows.push(runs);
        }
        for link in detect_links_in_grid_range(grid, base, base + vis_rows, ctx, &mut prober) {
            for span in link.spans {
                if span.row >= base && span.row < base + vis_rows {
                    rows[span.row - base].push((span.start, span.end));
                }
            }
        }
        for runs in &mut rows {
            runs.sort_unstable();
        }
        Self { rows }
    }

    /// True when the view cell (`x`, spanning 1 or 2 columns) is underlined.
    /// Mirror of `SearchView::hit`: inclusive ranges, wide-aware.
    pub fn hit(&self, view_row: usize, x: usize, span: usize) -> bool {
        let Some(runs) = self.rows.get(view_row) else {
            return false;
        };
        let right = x + span;
        runs.iter().any(|&(start, end)| start < right && x <= end)
    }

    /// Inspection helper (the renderer just never hits an empty run list).
    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.rows.iter().all(|r| r.is_empty())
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

/// Strip control characters (ESC/BEL could smuggle sequences into an
/// opener) and validate the scheme against [`ALLOWED_SCHEMES`]. `None` = refuse.
///
/// Strictly web-only (`http`, `https`, `ftp`, `mailto`). `file://` URIs are
/// handled separately through [`parse_file_uri`] and [`open_target`].
pub fn sanitize_uri(uri: &str) -> Option<String> {
    let cleaned: String = uri.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URI_CHARS {
        return None;
    }
    let scheme = trimmed.split_once(':')?.0.to_ascii_lowercase();
    if !ALLOWED_SCHEMES.contains(&scheme.as_str()) {
        return None;
    }
    Some(trimmed.to_string())
}

/// Argv for opening a web `uri` on `platform`, or `None` when refused.
/// The URI is passed as a single argument (no shell), so no escaping is
/// needed on macOS/Linux (`open`/`xdg-open` exec directly). On Windows the
/// launcher is `cmd /C start`, which *is* a shell: Rust's argv quoting only
/// quotes args containing space/tab/newline/quote, so cmd metacharacters
/// (`& | < > ( ) ^ % !`) in an attacker-controlled URI would be interpreted
/// as command separators. URIs containing them are refused on Windows.
/// Validation guarantees an allowlisted scheme, so the URI can never look
/// like an option to the opener.
pub fn open_command(uri: &str, platform: Platform) -> Option<Vec<String>> {
    let uri = sanitize_uri(uri)?;
    if platform == Platform::Windows && contains_cmd_metachars(&uri) {
        return None;
    }
    Some(match platform {
        Platform::Macos => vec!["open".to_string(), uri],
        Platform::Linux => vec!["xdg-open".to_string(), uri],
        Platform::Windows => vec![
            "cmd".to_string(),
            "/C".to_string(),
            "start".to_string(),
            String::new(),
            uri,
        ],
    })
}

/// True when `uri` contains characters `cmd.exe` interprets even inside a
/// quoted argv element (command separators, redirection, grouping, delayed
/// / environment-variable expansion). Controls/newlines are already stripped,
/// so only these printable metacharacters are checked.
fn contains_cmd_metachars(uri: &str) -> bool {
    uri.chars()
        .any(|c| matches!(c, '&' | '|' | '<' | '>' | '(' | ')' | '^' | '%' | '!' | '"'))
}

/// True when `ext` (without leading dot) is a dangerous bundle, launcher,
/// installer, or executable extension on `platform`.
pub fn is_bundle_or_launcher_ext(ext: &str, platform: Platform) -> bool {
    let list = match platform {
        Platform::Macos => MACOS_BUNDLE_EXTS,
        Platform::Linux => LINUX_BUNDLE_EXTS,
        Platform::Windows => WINDOWS_BUNDLE_EXTS,
    };
    list.iter().any(|&danger| ext.eq_ignore_ascii_case(danger))
}

fn path_has_dangerous_ext(path: &Path, platform: Platform) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| is_bundle_or_launcher_ext(ext, platform))
}

/// Classify a local target by inspecting both the clicked path and its
/// canonicalized target (catching symlinks to `.app` bundles or executables).
/// Returns `(is_bundle_or_launcher, is_executable_regular_file)`.
fn classify_local_file(
    path: &Path,
    canonical: Option<&Path>,
    meta: &std::fs::Metadata,
    platform: Platform,
) -> (bool, bool) {
    let is_bundle = path_has_dangerous_ext(path, platform)
        || canonical.is_some_and(|c| path_has_dangerous_ext(c, platform));
    #[cfg(unix)]
    let is_exec_file = {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && (meta.permissions().mode() & 0o111) != 0
    };
    #[cfg(not(unix))]
    let is_exec_file = {
        let _ = meta;
        false
    };
    (is_bundle, is_exec_file)
}

/// Validate a local path string before passing it to an OS opener or custom
/// command: must be absolute, non-empty, within [`MAX_URI_CHARS`], free of
/// control bytes, and never a Windows UNC path.
fn validated_local_path(path: &Path, platform: Platform) -> Option<&str> {
    let s = path.to_str()?;
    if s.is_empty() || s.len() > MAX_URI_CHARS || s.chars().any(char::is_control) {
        return None;
    }
    if platform == Platform::Windows {
        if s.starts_with("\\\\") || s.starts_with("//") || !is_windows_drive_path(s) {
            return None;
        }
    } else if !s.starts_with('/') || s.starts_with("//") {
        return None;
    }
    Some(s)
}

/// Action planned for a local file click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAction {
    Open,
    Reveal,
}

/// Argv for safely revealing `path` in the platform file manager instead of
/// executing it.
pub fn reveal_file_command(path: &Path, platform: Platform) -> Option<Vec<String>> {
    let path_str = validated_local_path(path, platform)?;
    Some(match platform {
        Platform::Macos => vec!["open".to_string(), "-R".to_string(), path_str.to_string()],
        Platform::Linux => {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(path);
            let parent_str = validated_local_path(parent, platform)?;
            vec!["xdg-open".to_string(), parent_str.to_string()]
        }
        Platform::Windows => vec!["explorer.exe".to_string(), format!("/select,{path_str}")],
    })
}

/// Argv for opening a safe local path with the platform default opener.
pub fn default_open_file_command(path: &Path, platform: Platform) -> Option<Vec<String>> {
    let path_str = validated_local_path(path, platform)?;
    if platform == Platform::Windows && contains_cmd_metachars(path_str) {
        return None;
    }
    Some(match platform {
        Platform::Macos => vec!["open".to_string(), path_str.to_string()],
        Platform::Linux => vec!["xdg-open".to_string(), path_str.to_string()],
        Platform::Windows => vec![
            "cmd".to_string(),
            "/C".to_string(),
            "start".to_string(),
            String::new(),
            path_str.to_string(),
        ],
    })
}

/// Build argv from a configured `[links] file_opener` template.
///
/// The template is split into argv tokens *first* (using
/// [`crate::pty::split_command_args`], no shell interpolation), and
/// `{path}`, `{line}`, `{col}` are expanded within each argument token
/// afterwards. `argv[0]` is never substituted, and `{path}` is replaced last
/// so filenames containing spaces, quotes, shell metacharacters, or literal
/// `{line}`/`{col}` text can never inject extra arguments or be re-expanded.
pub fn custom_file_opener_command(
    template: &str,
    target: &FileTarget,
    platform: Platform,
) -> Option<Vec<String>> {
    let path_str = validated_local_path(&target.path, platform)?;
    let tokens = crate::pty::split_command_args(template);
    let (program, rest) = tokens.split_first()?;
    if program.is_empty() || program.chars().any(char::is_control) {
        return None;
    }
    let mut argv = Vec::with_capacity(tokens.len() + 1);
    argv.push(program.clone());
    let mut saw_path = false;
    for token in rest {
        if token.contains("{path}") {
            saw_path = true;
        }
        let Some(expanded) = expand_opener_arg(token, path_str, target.line, target.col) else {
            continue;
        };
        argv.push(expanded);
    }
    if !saw_path {
        argv.push(path_str.to_string());
    }
    Some(argv)
}

/// Expand `{path}`, `{line}`, `{col}` inside one already-split argv token.
/// Returns `None` when a standalone optional location arg (`+{line}`,
/// `+{line}:{col}`, `--line={line}`) should be omitted because no line exists.
fn expand_opener_arg(
    token: &str,
    path_str: &str,
    line: Option<u32>,
    col: Option<u32>,
) -> Option<String> {
    if !token.contains("{path}") {
        if token == "+{line}:{col}" {
            let l = line?;
            return Some(match col {
                Some(c) => format!("+{l}:{c}"),
                None => format!("+{l}"),
            });
        }
        if token == "+{line}" {
            return Some(format!("+{}", line?));
        }
        if let Some(prefix) = token.strip_suffix("={line}")
            && !prefix.is_empty()
            && !prefix.contains("{col}")
        {
            return Some(format!("{prefix}={}", line?));
        }
    }
    // Expand `:line:col` / `:line` / `:col` segments first on the template
    // token (before substituting `{path}`, so a filename literally containing
    // `{line}` or `{col}` is never touched).
    let mut s = token.to_string();
    if s.contains(":{line}:{col}") {
        let replacement = match (line, col) {
            (Some(l), Some(c)) => format!(":{l}:{c}"),
            (Some(l), None) => format!(":{l}"),
            (None, _) => String::new(),
        };
        s = s.replace(":{line}:{col}", &replacement);
    }
    if s.contains(":{line}") {
        let replacement = match line {
            Some(l) => format!(":{l}"),
            None => String::new(),
        };
        s = s.replace(":{line}", &replacement);
    }
    if s.contains(":{col}") {
        let replacement = match col {
            Some(c) => format!(":{c}"),
            None => String::new(),
        };
        s = s.replace(":{col}", &replacement);
    }
    if s.contains("{line}") {
        s = s.replace("{line}", &line.unwrap_or(1).to_string());
    }
    if s.contains("{col}") {
        s = s.replace("{col}", &col.unwrap_or(1).to_string());
    }
    if s.contains("{path}") {
        s = s.replace("{path}", path_str);
    }
    Some(s)
}

/// Decide the action (`Open` vs `Reveal`) and argv for opening a local file.
///
/// - Dangerous bundles/launchers (`.app`, `.command`, `.pkg`, `.dmg`,
///   `.desktop`, `.exe`, …) always reveal in the file manager.
/// - With no custom `file_opener`, executable regular files (`+x` on Unix)
///   also reveal in the file manager instead of launching.
/// - With a custom `file_opener`, regular files (including `+x` scripts) and
///   plain directories open in the configured command.
pub fn plan_file_open(
    target: &FileTarget,
    file_opener: &str,
    is_bundle: bool,
    is_exec_file: bool,
    platform: Platform,
) -> Option<(FileAction, Vec<String>)> {
    let custom = !file_opener.trim().is_empty();
    if is_bundle || (!custom && is_exec_file) {
        return reveal_file_command(&target.path, platform).map(|argv| (FileAction::Reveal, argv));
    }
    if custom {
        return custom_file_opener_command(file_opener, target, platform)
            .map(|argv| (FileAction::Open, argv));
    }
    default_open_file_command(&target.path, platform).map(|argv| (FileAction::Open, argv))
}

#[derive(Debug)]
pub enum OpenError {
    /// URI or path failed validation (scheme not allowed / remote host /
    /// local files disabled / empty / oversized).
    Rejected,
    /// Local path does not exist (or is not a regular file / directory).
    NotFound,
    Spawn(std::io::Error),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected => write!(f, "target not allowed"),
            Self::NotFound => write!(f, "file not found"),
            Self::Spawn(e) => write!(f, "{e}"),
        }
    }
}

/// Outcome of opening a [`LinkTarget`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenOutcome {
    /// Opened in the browser, default app, or custom `file_opener`.
    Opened(u32),
    /// Revealed in the platform file manager instead of executing.
    Revealed(u32),
}

/// Spawn `argv` detached with null stdio. When `macos_path_fallback` is true
/// and `argv[0]` is a bare program name missing from launchd's minimal `PATH`,
/// also checks standard macOS user binary directories so `code` / `zed` /
/// `cursor` / `subl` work when launched from `Cometty.app`.
fn spawn_detached(argv: &[String], macos_path_fallback: bool) -> Result<u32, OpenError> {
    let (program, args) = argv.split_first().ok_or(OpenError::Rejected)?;
    let spawn = |prog: &Path| {
        let mut command = std::process::Command::new(prog);
        command
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command.spawn()
    };
    match spawn(Path::new(program)) {
        Ok(child) => Ok(child.id()),
        Err(err)
            if macos_path_fallback
                && cfg!(target_os = "macos")
                && err.kind() == std::io::ErrorKind::NotFound
                && is_bare_program_name(program) =>
        {
            for dir in macos_fallback_bin_dirs() {
                let candidate = dir.join(program);
                if candidate.is_file() {
                    return spawn(&candidate)
                        .map(|child| child.id())
                        .map_err(OpenError::Spawn);
                }
            }
            Err(OpenError::Spawn(err))
        }
        Err(err) => Err(OpenError::Spawn(err)),
    }
}

fn is_bare_program_name(program: &str) -> bool {
    !program.is_empty()
        && !matches!(program, "." | "..")
        && !program.contains('/')
        && !program.contains('\\')
}

fn macos_fallback_bin_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    if let Some(home) = crate::procinfo::home() {
        dirs.push(PathBuf::from(home).join(".local/bin"));
    }
    dirs
}

/// Hand a web `uri` to the platform opener, detached. Returns the spawned pid.
/// Strictly web-only (`http`, `https`, `ftp`, `mailto`).
pub fn open(uri: &str) -> Result<u32, OpenError> {
    let argv = open_command(uri, platform()).ok_or(OpenError::Rejected)?;
    spawn_detached(&argv, false)
}

/// Open a resolved [`LinkTarget`] according to `config` and local-file safety
/// guardrails.
pub fn open_target(target: &LinkTarget, config: &LinksConfig) -> Result<OpenOutcome, OpenError> {
    match target {
        LinkTarget::Url(uri) => open(uri).map(OpenOutcome::Opened),
        LinkTarget::File(file) => open_file(file, config),
    }
}

fn open_file(target: &FileTarget, config: &LinksConfig) -> Result<OpenOutcome, OpenError> {
    if !config.open_files {
        return Err(OpenError::Rejected);
    }
    let meta = std::fs::metadata(&target.path).map_err(|_| OpenError::NotFound)?;
    if !meta.is_file() && !meta.is_dir() {
        return Err(OpenError::Rejected);
    }
    let canonical = std::fs::canonicalize(&target.path).ok();
    let plat = platform();
    let (is_bundle, is_exec_file) =
        classify_local_file(&target.path, canonical.as_deref(), &meta, plat);
    let (action, argv) = plan_file_open(target, &config.file_opener, is_bundle, is_exec_file, plat)
        .ok_or(OpenError::Rejected)?;
    let use_macos_fallback = action == FileAction::Open && !config.file_opener.trim().is_empty();
    let pid = spawn_detached(&argv, use_macos_fallback)?;
    Ok(match action {
        FileAction::Open => OpenOutcome::Opened(pid),
        FileAction::Reveal => OpenOutcome::Revealed(pid),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn cells(text: &str) -> Vec<Cell> {
        text.chars()
            .map(|ch| Cell {
                ch,
                ..Default::default()
            })
            .collect()
    }

    fn spans(text: &str) -> Vec<(usize, usize)> {
        detect_urls(&cells(text))
            .into_iter()
            .map(|s| (s.start, s.end))
            .collect()
    }

    fn mock_ctx<'a>(cwd: Option<&'a str>, home: Option<&'a str>) -> LinkContext<'a> {
        LinkContext {
            detect_urls: true,
            open_files: true,
            detect_paths: true,
            cwd,
            home,
            local_host: Some("MacBook.local"),
            platform: Platform::Macos,
        }
    }

    fn detect_mock(text: &str, ctx: &LinkContext<'_>, existing: &[&str]) -> Vec<DetectedLink> {
        let set: HashSet<PathBuf> = existing.iter().map(PathBuf::from).collect();
        let mut prober = ProbeCache::new(|p: &Path| set.contains(&clean_path(p)), MAX_PATH_PROBES);
        detect_links_in_row_with_prober(&cells(text), ctx, &mut prober)
    }

    #[test]
    fn detects_schemes_and_www() {
        assert_eq!(spans("see https://example.com now"), vec![(4, 22)]);
        assert_eq!(spans("HTTP://EXAMPLE.COM"), vec![(0, 17)]);
        assert_eq!(spans("www.example.com"), vec![(0, 14)]);
        assert_eq!(spans("ftp://host/file"), vec![(0, 14)]);
        assert_eq!(spans("mailto:a@b.c"), vec![(0, 11)]);
        // Web-only `detect_urls` never emits `file://`.
        assert!(spans("file:///tmp/x").is_empty());
        // A nested prefix stays one link, not two overlapping ones.
        assert_eq!(spans("https://www.example.com"), vec![(0, 22)]);
    }

    #[test]
    fn rejects_non_urls_and_prefix_soup() {
        assert!(spans("plain text").is_empty());
        // No word boundary: part of a larger token.
        assert!(spans("xhttps://example.com").is_empty());
        assert!(spans("awww.example.com").is_empty());
        // Bare scheme with nothing after it.
        assert!(spans("http://").is_empty());
        assert!(spans("https:// ").is_empty());
    }

    #[test]
    fn trims_sentence_punctuation_and_brackets() {
        assert_eq!(spans("(https://example.com)."), vec![(1, 19)]);
        assert_eq!(spans("see https://x.y, then"), vec![(4, 14)]);
        // Balanced brackets survive; unbalanced closers are trimmed.
        assert_eq!(spans("https://x.y/a(b)"), vec![(0, 15)]);
        assert_eq!(spans("https://x.y/a(b))"), vec![(0, 15)]);
        assert_eq!(trim_url("https://x.y/a(b)"), "https://x.y/a(b)");
        assert_eq!(trim_url("https://x.y!"), "https://x.y");
    }

    #[test]
    fn multiple_urls_and_wide_cells() {
        let row = cells("https://a.b and https://c.d");
        let found = detect_urls(&row);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].start, found[0].end), (0, 10));
        assert_eq!((found[1].start, found[1].end), (16, 26));
        // A wide cell before the URL shifts columns but not bytes.
        let mut wide = cells("中 https://a.b");
        wide[0].width = 2;
        wide.insert(
            1,
            Cell {
                width: 0,
                ..Default::default()
            },
        );
        let found = detect_urls(&wide);
        assert_eq!((found[0].start, found[0].end), (3, 13));
        assert_eq!(url_text(&wide, found[0]), "https://a.b");
    }

    #[test]
    fn detected_url_at_resolves_continuations() {
        let row = cells("https://a.b tail");
        assert_eq!(detected_url_at(&row, 3).as_deref(), Some("https://a.b"));
        assert_eq!(detected_url_at(&row, 0).as_deref(), Some("https://a.b"));
        assert_eq!(detected_url_at(&row, 12), None, "outside the URL");
        // A wide cell before the URL shifts columns but not bytes; a click
        // anywhere in the URL (continuation included) resolves to its lead.
        let mut wide = cells("中https://a.b");
        wide[0].width = 2;
        wide.insert(
            1,
            Cell {
                width: 0,
                ..Default::default()
            },
        );
        assert_eq!(detected_url_at(&wide, 2).as_deref(), Some("https://a.b"));
        assert_eq!(detected_url_at(&wide, 3).as_deref(), Some("https://a.b"));
    }

    #[test]
    fn hint_runs_merge_osc8_and_prefer_it_over_detection() {
        let mut row = cells("link https://a.b");
        // OSC 8 on the word `link`.
        for c in row.iter_mut().take(4) {
            c.hyperlink = Some(7);
        }
        let runs = hint_runs(&row, true);
        assert_eq!(runs, vec![(0, 3), (5, 15)]);
        // The URL itself is an OSC 8 link: detection must not duplicate it.
        let mut row2 = cells("https://a.b");
        for c in row2.iter_mut() {
            c.hyperlink = Some(1);
        }
        assert_eq!(hint_runs(&row2, true), vec![(0, 10)]);
        // URL detection can be disabled.
        assert_eq!(hint_runs(&row, false), vec![(0, 3)]);
    }

    #[test]
    fn hint_view_hit_covers_wide_runs() {
        let view = HintView {
            rows: vec![vec![(2, 4)]],
        };
        assert!(!view.hit(0, 1, 1));
        assert!(view.hit(0, 2, 1));
        assert!(view.hit(0, 4, 1));
        assert!(!view.hit(0, 5, 1));
        assert!(!view.hit(1, 2, 1));
        // Wide cell starting inside the run is hit from both halves.
        assert!(view.hit(0, 4, 2));
        assert!(!view.is_empty());
        assert!(HintView::default().is_empty());
    }

    #[test]
    fn sanitize_requires_allowlisted_scheme() {
        assert_eq!(
            sanitize_uri("  https://x.y  ").as_deref(),
            Some("https://x.y")
        );
        assert!(sanitize_uri("javascript:alert(1)").is_none());
        assert!(sanitize_uri("vscode://file/x").is_none());
        assert!(sanitize_uri("file:///tmp/x").is_none());
        assert!(sanitize_uri("").is_none());
        assert!(sanitize_uri("no-scheme").is_none());
        // Control bytes are stripped, not rejected outright.
        assert_eq!(
            sanitize_uri("https://x\u{7}.y").as_deref(),
            Some("https://x.y")
        );
        // Oversized URIs are refused.
        let huge = format!("https://x.y/{}", "a".repeat(MAX_URI_CHARS));
        assert!(sanitize_uri(&huge).is_none());
    }

    #[test]
    fn open_command_per_platform_stays_web_only() {
        assert_eq!(
            open_command("https://x.y", Platform::Macos).unwrap(),
            vec!["open", "https://x.y"]
        );
        assert_eq!(
            open_command("https://x.y", Platform::Linux).unwrap(),
            vec!["xdg-open", "https://x.y"]
        );
        assert_eq!(
            open_command("https://x.y", Platform::Windows).unwrap(),
            vec!["cmd", "/C", "start", "", "https://x.y"]
        );
        assert!(open_command("javascript:x", Platform::Linux).is_none());
        // The web-only `open_command` (also used by the updater) refuses
        // `file://` on every platform.
        assert!(open_command("file:///tmp/x", Platform::Macos).is_none());
        assert!(open_command("file:///tmp/x", Platform::Linux).is_none());
        assert!(open_command("file:///tmp/x", Platform::Windows).is_none());
    }

    #[test]
    fn windows_refuses_cmd_metachars_others_accept() {
        // `&` would chain a second command under `cmd /C start`.
        assert!(open_command("https://x.y/&calc", Platform::Windows).is_none());
        for evil in [
            "https://x.y/a|b",
            "https://x.y/a>b",
            "https://x.y/a<b",
            "https://x.y/(b)",
            "https://x.y/a^b",
            "https://x.y/%PATH%",
            "https://x.y/a!b",
            "https://x.y/a\"b",
        ] {
            assert!(
                open_command(evil, Platform::Windows).is_none(),
                "{evil} must be refused on Windows"
            );
            // macOS/Linux exec the opener directly (no shell), so the same
            // URI stays openable there.
            assert!(
                open_command(evil, Platform::Macos).is_some(),
                "{evil} must stay openable on macOS"
            );
            assert!(
                open_command(evil, Platform::Linux).is_some(),
                "{evil} must stay openable on Linux"
            );
        }
        // Benign query/fragment characters still pass on Windows.
        assert!(open_command("https://x.y/a?b=c#frag", Platform::Windows).is_some());
        // Fail-closed tradeoff: `&` is legitimate in multi-param queries
        // (`?a=1&b=2`) but indistinguishable from cmd chaining, so such URLs
        // are refused on Windows (copy-paste still works).
        assert!(open_command("https://x.y/a?a=1&b=2", Platform::Windows).is_none());
    }

    #[test]
    fn www_detection_round_trips_to_open() {
        let row = cells("see www.example.com/x now");
        let url = detected_url_at(&row, 5).expect("www. must be detected");
        assert_eq!(url, "https://www.example.com/x");
        for platform in [Platform::Macos, Platform::Linux, Platform::Windows] {
            assert!(
                open_command(&url, platform).is_some(),
                "normalized www. URL must open on {platform:?}"
            );
        }
        let row = cells("WWW.EXAMPLE.COM");
        assert_eq!(
            detected_url_at(&row, 0).as_deref(),
            Some("https://WWW.EXAMPLE.COM")
        );
    }

    #[test]
    fn local_file_host_matching() {
        assert!(is_local_file_host("", Some("MacBook.local")));
        assert!(is_local_file_host("localhost", Some("MacBook.local")));
        assert!(is_local_file_host("LOCALHOST", None));
        assert!(is_local_file_host("MacBook.local", Some("MacBook.local")));
        assert!(is_local_file_host("macbook.local", Some("MacBook.local")));
        assert!(is_local_file_host("macbook", Some("MacBook.local")));
        assert!(is_local_file_host("macbook.local", Some("macbook")));
        assert!(!is_local_file_host("remote-server", Some("MacBook.local")));
        assert!(!is_local_file_host(
            "evil.example.com",
            Some("MacBook.local")
        ));
        assert!(!is_local_file_host("MacBook.local", None));
        assert!(!is_local_file_host(".", Some("MacBook.local")));
        assert!(!is_local_file_host("..", Some("MacBook.local")));
        assert!(!is_local_file_host(".local", Some(".local")));
    }

    #[test]
    fn parse_file_uri_handles_hosts_decoding_fragments_and_rejects_bad() {
        let local = Some("MacBook.local");
        assert_eq!(
            parse_file_uri("file:///Users/me/my%20file.txt", local, Platform::Macos),
            Some(FileTarget {
                path: PathBuf::from("/Users/me/my file.txt"),
                line: None,
                col: None,
            })
        );
        assert_eq!(
            parse_file_uri("file://localhost/tmp/a.rs#L42C10", local, Platform::Macos),
            Some(FileTarget {
                path: PathBuf::from("/tmp/a.rs"),
                line: Some(42),
                col: Some(10),
            })
        );
        assert_eq!(
            parse_file_uri("FILE://macbook/tmp/a.rs#42", local, Platform::Macos),
            Some(FileTarget {
                path: PathBuf::from("/tmp/a.rs"),
                line: Some(42),
                col: None,
            })
        );
        // Remote host refused.
        assert_eq!(
            parse_file_uri("file://remote.box/etc/passwd", local, Platform::Macos),
            None
        );
        // Encoded NUL / control bytes refused.
        assert_eq!(
            parse_file_uri("file:///tmp/a%00b", local, Platform::Macos),
            None
        );
        assert_eq!(
            parse_file_uri("file:///tmp/a%0Ab", local, Platform::Macos),
            None
        );
        // Double-slash authority/UNC-like refused.
        assert_eq!(
            parse_file_uri("file:////host/share", local, Platform::Macos),
            None
        );
        // Windows drive URI strips leading slash; UNC refused.
        assert_eq!(
            parse_file_uri("file:///C:/Users/me/a.rs", local, Platform::Windows),
            Some(FileTarget {
                path: PathBuf::from("C:/Users/me/a.rs"),
                line: None,
                col: None,
            })
        );
        assert_eq!(
            parse_file_uri("file://server/share/a.rs", local, Platform::Windows),
            None
        );
    }

    #[test]
    fn detects_local_paths_file_urls_locations_and_skips_prose() {
        let ctx = mock_ctx(Some("/work/repo"), Some("/Users/me"));
        let existing = &[
            "/etc/hosts",
            "/Users/me/notes.md",
            "/Users/me/My Notes.md",
            "/work/repo/src/links.rs",
            "/work/repo/README.md",
            "/work/repo/.gitignore",
            "/work/repo/docs",
            "/work/repo/docs/",
            "/work/other/Cargo.toml",
            "/usr/local/bin",
            "/usr/bin",
        ];

        // Absolute, home, explicit relative, implicit relative, dotfile, extension.
        let found = detect_mock("open /etc/hosts now", &ctx, existing);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].span.start, found[0].span.end), (5, 14));
        assert_eq!(
            found[0].target,
            LinkTarget::File(FileTarget {
                path: PathBuf::from("/etc/hosts"),
                line: None,
                col: None,
            })
        );

        let found = detect_mock("see ~/notes.md.", &ctx, existing);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].span.start, found[0].span.end), (4, 13));
        assert_eq!(
            found[0].target,
            LinkTarget::File(FileTarget {
                path: PathBuf::from("/Users/me/notes.md"),
                line: None,
                col: None,
            })
        );

        // Compiler output with :line:col and trailing `:`.
        let found = detect_mock("  --> src/links.rs:42:10:", &ctx, existing);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].span.start, found[0].span.end), (6, 23));
        assert_eq!(
            found[0].target,
            LinkTarget::File(FileTarget {
                path: PathBuf::from("/work/repo/src/links.rs"),
                line: Some(42),
                col: Some(10),
            })
        );

        // TypeScript/MSVC `(line,col)` format.
        let found = detect_mock("src/links.rs(42,10): error", &ctx, existing);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].span.start, found[0].span.end), (0, 18));
        assert_eq!(
            found[0].target,
            LinkTarget::File(FileTarget {
                path: PathBuf::from("/work/repo/src/links.rs"),
                line: Some(42),
                col: Some(10),
            })
        );

        // Explicit `./` and `../` plus single-file `README.md`, `.gitignore`, `docs/`.
        let found = detect_mock("./src/links.rs README.md .gitignore docs/", &ctx, existing);
        assert_eq!(found.len(), 4);
        assert_eq!(
            found[0].target,
            LinkTarget::File(FileTarget {
                path: PathBuf::from("/work/repo/src/links.rs"),
                line: None,
                col: None,
            })
        );
        assert_eq!(
            found[1].target,
            LinkTarget::File(FileTarget {
                path: PathBuf::from("/work/repo/README.md"),
                line: None,
                col: None,
            })
        );
        assert_eq!(
            found[2].target,
            LinkTarget::File(FileTarget {
                path: PathBuf::from("/work/repo/.gitignore"),
                line: None,
                col: None,
            })
        );

        // `git diff` a/ and b/ prefixes fall back to stripped path.
        let found = detect_mock("+++ b/src/links.rs", &ctx, existing);
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].target,
            LinkTarget::File(FileTarget {
                path: PathBuf::from("/work/repo/src/links.rs"),
                line: None,
                col: None,
            })
        );

        // Quoted path with spaces.
        let found = detect_mock("File \"/Users/me/My Notes.md\", line 5", &ctx, existing);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].span.start, found[0].span.end), (6, 26));
        assert_eq!(
            found[0].target,
            LinkTarget::File(FileTarget {
                path: PathBuf::from("/Users/me/My Notes.md"),
                line: None,
                col: None,
            })
        );

        // Flag value after `=` and colon-separated PATH.
        let found = detect_mock(
            "--config=/etc/hosts PATH=/usr/local/bin:/usr/bin",
            &ctx,
            existing,
        );
        assert_eq!(found.len(), 3);
        assert_eq!(
            found[0].target,
            LinkTarget::File(FileTarget {
                path: PathBuf::from("/etc/hosts"),
                line: None,
                col: None,
            })
        );
        assert_eq!(
            found[1].target,
            LinkTarget::File(FileTarget {
                path: PathBuf::from("/usr/local/bin"),
                line: None,
                col: None,
            })
        );
        assert_eq!(
            found[2].target,
            LinkTarget::File(FileTarget {
                path: PathBuf::from("/usr/bin"),
                line: None,
                col: None,
            })
        );

        // Prefix before colon (`error:src/links.rs:42`).
        let found = detect_mock("error:src/links.rs:42", &ctx, existing);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].span.start, found[0].span.end), (6, 20));
        assert_eq!(
            found[0].target,
            LinkTarget::File(FileTarget {
                path: PathBuf::from("/work/repo/src/links.rs"),
                line: Some(42),
                col: None,
            })
        );

        // Local `file://` URL detected; remote `file://` URL skipped.
        let found = detect_mock(
            "file:///etc/hosts file://remote-box/etc/hosts",
            &ctx,
            existing,
        );
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].span.start, found[0].span.end), (0, 16));

        // Web URL does NOT also match `/etc/hosts` inside its path!
        let found = detect_mock("https://example.com/etc/hosts", &ctx, existing);
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].target,
            LinkTarget::Url("https://example.com/etc/hosts".to_string())
        );

        // Prose, bare single-word `docs` (no `/` or `.`), comments `//etc/hosts`,
        // bare `/`, version numbers, and nonexistent paths are NOT matched.
        assert!(
            detect_mock(
                "see docs and //etc/hosts or / or v1.2.3 or read/write or missing/file.rs",
                &ctx,
                existing
            )
            .is_empty()
        );
    }

    #[test]
    fn wide_cells_and_quoted_prose_keep_accurate_columns() {
        let ctx = mock_ctx(Some("/work/repo"), Some("/Users/me"));
        let existing: HashSet<PathBuf> = [PathBuf::from("/work/repo/src/links.rs")]
            .into_iter()
            .collect();
        let mut row = cells("中 \"see src/links.rs:7\"");
        row[0].width = 2;
        row.insert(
            1,
            Cell {
                width: 0,
                ..Default::default()
            },
        );
        let mut prober = ProbeCache::new(|p: &Path| existing.contains(&clean_path(p)), 64);
        let found = detect_links_in_row_with_prober(&row, &ctx, &mut prober);
        assert_eq!(found.len(), 1);
        assert_eq!(url_text(&row, found[0].span), "src/links.rs:7");
        assert_eq!(
            found[0].target,
            LinkTarget::File(FileTarget {
                path: PathBuf::from("/work/repo/src/links.rs"),
                line: Some(7),
                col: None,
            })
        );
    }

    #[test]
    fn probe_cache_deduplicates_and_caps_work() {
        let mut calls = 0usize;
        let mut prober = ProbeCache::new(
            |_p: &Path| {
                calls += 1;
                false
            },
            3,
        );
        assert!(!prober.exists(Path::new("/a")));
        assert!(!prober.exists(Path::new("/a"))); // cached hit
        assert!(!prober.exists(Path::new("/b")));
        assert!(!prober.exists(Path::new("/c")));
        assert!(!prober.exists(Path::new("/d"))); // over cap -> skipped
        assert_eq!(calls, 3);
    }

    #[test]
    fn osc8_hint_view_filters_remote_and_disallowed_schemes() {
        let mut g = crate::grid::Grid::new(40, 1, crate::theme::Theme::default());
        g.set_hyperlink(Some("file:///etc/hosts"));
        for ch in "local".chars() {
            g.put_char(ch);
        }
        g.set_hyperlink(None);
        g.put_char(' ');
        g.set_hyperlink(Some("file://remote.example/etc/hosts"));
        for ch in "remote".chars() {
            g.put_char(ch);
        }
        g.set_hyperlink(None);
        g.put_char(' ');
        g.set_hyperlink(Some("javascript:alert(1)"));
        for ch in "evil".chars() {
            g.put_char(ch);
        }
        g.set_hyperlink(None);

        let ctx = mock_ctx(Some("/work"), Some("/Users/me"));
        let view = HintView::build_with_probe(&g, &ctx, |p| p == Path::new("/etc/hosts"));
        // Only the local existing file:// OSC 8 run is underlined.
        assert_eq!(view.rows[0], vec![(0, 4)]);

        // When `open_files = false`, even local file:// OSC 8 is hidden.
        let mut off = ctx;
        off.open_files = false;
        let view = HintView::build_with_probe(&g, &off, |p| p == Path::new("/etc/hosts"));
        assert!(view.rows[0].is_empty());
    }

    #[test]
    fn custom_file_opener_substitutes_safely_and_handles_optional_line_col() {
        let target_full = FileTarget {
            path: PathBuf::from("/Users/me/My Notes {line}.md"),
            line: Some(42),
            col: Some(10),
        };
        let target_line = FileTarget {
            path: PathBuf::from("/work/src/links.rs"),
            line: Some(42),
            col: None,
        };
        let target_plain = FileTarget {
            path: PathBuf::from("/work/src/links.rs"),
            line: None,
            col: None,
        };

        // VS Code / Zed `{path}:{line}:{col}` style.
        assert_eq!(
            custom_file_opener_command(
                "code -g {path}:{line}:{col}",
                &target_full,
                Platform::Macos
            )
            .unwrap(),
            vec!["code", "-g", "/Users/me/My Notes {line}.md:42:10"]
        );
        assert_eq!(
            custom_file_opener_command(
                "code -g {path}:{line}:{col}",
                &target_line,
                Platform::Macos
            )
            .unwrap(),
            vec!["code", "-g", "/work/src/links.rs:42"]
        );
        assert_eq!(
            custom_file_opener_command(
                "code -g {path}:{line}:{col}",
                &target_plain,
                Platform::Macos
            )
            .unwrap(),
            vec!["code", "-g", "/work/src/links.rs"]
        );

        // `+{line}` drops cleanly when no line is present.
        assert_eq!(
            custom_file_opener_command("nvim +{line} {path}", &target_line, Platform::Macos)
                .unwrap(),
            vec!["nvim", "+42", "/work/src/links.rs"]
        );
        assert_eq!(
            custom_file_opener_command("nvim +{line} {path}", &target_plain, Platform::Macos)
                .unwrap(),
            vec!["nvim", "/work/src/links.rs"]
        );

        // Standalone `{line}` defaults to 1 so `--line` never dangles.
        assert_eq!(
            custom_file_opener_command("idea --line {line} {path}", &target_plain, Platform::Macos)
                .unwrap(),
            vec!["idea", "--line", "1", "/work/src/links.rs"]
        );

        // No `{path}` placeholder -> path appended as final argument.
        assert_eq!(
            custom_file_opener_command(
                "open -a \"Visual Studio Code\"",
                &target_plain,
                Platform::Macos
            )
            .unwrap(),
            vec!["open", "-a", "Visual Studio Code", "/work/src/links.rs"]
        );

        // Shell metacharacters / spaces in filename stay inside a single arg.
        let scary = FileTarget {
            path: PathBuf::from("/tmp/a $(touch pwned); rm -rf .txt"),
            line: Some(3),
            col: None,
        };
        let argv =
            custom_file_opener_command("zed {path}:{line}:{col}", &scary, Platform::Macos).unwrap();
        assert_eq!(argv.len(), 2);
        assert_eq!(argv[0], "zed");
        assert_eq!(argv[1], "/tmp/a $(touch pwned); rm -rf .txt:3");
    }

    #[test]
    fn guardrails_plan_reveal_for_executables_and_bundles() {
        let app = FileTarget {
            path: PathBuf::from("/Applications/Calculator.app"),
            line: None,
            col: None,
        };
        let script = FileTarget {
            path: PathBuf::from("/work/scripts/release.sh"),
            line: Some(12),
            col: None,
        };
        let doc = FileTarget {
            path: PathBuf::from("/work/README.md"),
            line: None,
            col: None,
        };

        // Bundles ALWAYS reveal, even with a custom `file_opener`.
        assert_eq!(
            plan_file_open(&app, "", true, false, Platform::Macos),
            Some((
                FileAction::Reveal,
                vec![
                    "open".into(),
                    "-R".into(),
                    "/Applications/Calculator.app".into()
                ]
            ))
        );
        assert_eq!(
            plan_file_open(&app, "code -g {path}", true, false, Platform::Macos),
            Some((
                FileAction::Reveal,
                vec![
                    "open".into(),
                    "-R".into(),
                    "/Applications/Calculator.app".into()
                ]
            ))
        );

        // Executable regular file: reveals under OS default, opens in custom editor.
        assert_eq!(
            plan_file_open(&script, "", false, true, Platform::Macos),
            Some((
                FileAction::Reveal,
                vec![
                    "open".into(),
                    "-R".into(),
                    "/work/scripts/release.sh".into()
                ]
            ))
        );
        assert_eq!(
            plan_file_open(&script, "", false, true, Platform::Linux),
            Some((
                FileAction::Reveal,
                vec!["xdg-open".into(), "/work/scripts".into()]
            ))
        );
        assert_eq!(
            plan_file_open(
                &script,
                "code -g {path}:{line}",
                false,
                true,
                Platform::Macos
            ),
            Some((
                FileAction::Open,
                vec![
                    "code".into(),
                    "-g".into(),
                    "/work/scripts/release.sh:12".into()
                ]
            ))
        );

        // Safe non-executable doc opens directly under OS default.
        assert_eq!(
            plan_file_open(&doc, "", false, false, Platform::Macos),
            Some((
                FileAction::Open,
                vec!["open".into(), "/work/README.md".into()]
            ))
        );
        assert_eq!(
            plan_file_open(&doc, "", false, false, Platform::Linux),
            Some((
                FileAction::Open,
                vec!["xdg-open".into(), "/work/README.md".into()]
            ))
        );

        // Windows: `.js` is dangerous there, safe on macOS/Linux.
        assert!(is_bundle_or_launcher_ext("js", Platform::Windows));
        assert!(!is_bundle_or_launcher_ext("js", Platform::Macos));
        assert!(!is_bundle_or_launcher_ext("js", Platform::Linux));
        let win_exe = FileTarget {
            path: PathBuf::from(r"C:\Users\me\tool.exe"),
            line: None,
            col: None,
        };
        assert_eq!(
            plan_file_open(&win_exe, "", true, false, Platform::Windows),
            Some((
                FileAction::Reveal,
                vec![
                    "explorer.exe".into(),
                    r"/select,C:\Users\me\tool.exe".into()
                ]
            ))
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_to_bundle_or_executable_is_caught_by_canonical_check() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = std::env::temp_dir().join(format!(
            "cometty-links-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        // 1. Symlink `harmless.txt -> Fake.app` (a directory bundle).
        let app_dir = dir.join("Fake.app");
        std::fs::create_dir_all(&app_dir).unwrap();
        let link_to_app = dir.join("harmless.txt");
        symlink(&app_dir, &link_to_app).unwrap();
        let meta = std::fs::metadata(&link_to_app).unwrap();
        let canon = std::fs::canonicalize(&link_to_app).ok();
        let (is_bundle, _) =
            classify_local_file(&link_to_app, canon.as_deref(), &meta, Platform::Macos);
        assert!(
            is_bundle,
            "symlink to .app bundle must trigger bundle guardrail"
        );

        // 2. Symlink `notes.md -> exec_bin` (+x regular file).
        let exec_bin = dir.join("exec_bin");
        std::fs::write(&exec_bin, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&exec_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link_to_exec = dir.join("notes.md");
        symlink(&exec_bin, &link_to_exec).unwrap();
        let meta = std::fs::metadata(&link_to_exec).unwrap();
        let canon = std::fs::canonicalize(&link_to_exec).ok();
        let (_, is_exec) =
            classify_local_file(&link_to_exec, canon.as_deref(), &meta, Platform::Macos);
        assert!(
            is_exec,
            "symlink to +x binary must trigger executable guardrail"
        );

        // 3. Regular non-executable file passes both guardrails.
        let plain = dir.join("plain.txt");
        std::fs::write(&plain, b"hello").unwrap();
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
        let meta = std::fs::metadata(&plain).unwrap();
        let canon = std::fs::canonicalize(&plain).ok();
        let (is_bundle, is_exec) =
            classify_local_file(&plain, canon.as_deref(), &meta, Platform::Macos);
        assert!(!is_bundle && !is_exec);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn real_fs_detection_hint_view_and_open_guards() {
        let dir = std::env::temp_dir().join(format!(
            "cometty-links-fs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let sub = dir.join("src");
        std::fs::create_dir_all(&sub).unwrap();
        let file = sub.join("hello.rs");
        std::fs::write(&file, b"fn main() {}\n").unwrap();

        let dir_str = dir.to_str().unwrap();
        let file_uri = format!("file://localhost{}", file.to_str().unwrap());
        let local_host = crate::procinfo::hostname();
        let ctx = LinkContext {
            detect_urls: true,
            open_files: true,
            detect_paths: true,
            cwd: Some(dir_str),
            home: None,
            local_host: local_host.as_deref(),
            platform: platform(),
        };

        let line = format!("see src/hello.rs:1:4 and missing/nope.rs and {file_uri}");
        let row = cells(&line);
        let found = detect_links_in_row(&row, &ctx);
        assert_eq!(found.len(), 2);
        assert_eq!(
            found[0].target,
            LinkTarget::File(FileTarget {
                path: file.clone(),
                line: Some(1),
                col: Some(4),
            })
        );
        assert_eq!(
            found[1].target,
            LinkTarget::File(FileTarget {
                path: file.clone(),
                line: None,
                col: None,
            })
        );
        assert_eq!(
            detected_link_at(&row, 5, &ctx),
            Some(found[0].target.clone())
        );
        assert_eq!(detected_link_at(&row, 26, &ctx), None);

        // `HintView::build_with` uses the real filesystem probe cleanly.
        let mut g =
            crate::grid::Grid::new(line.chars().count() + 4, 1, crate::theme::Theme::default());
        for ch in line.chars() {
            g.put_char(ch);
        }
        let view = HintView::build_with(&g, &ctx);
        assert_eq!(view.rows[0].len(), 2);

        // `open_target` enforces `open_files = false` and missing-file checks
        // before spawning any external process.
        let disabled = LinksConfig {
            open_files: false,
            ..LinksConfig::default()
        };
        assert!(matches!(
            open_target(&found[0].target, &disabled),
            Err(OpenError::Rejected)
        ));
        let missing = LinkTarget::File(FileTarget {
            path: dir.join("does-not-exist.rs"),
            line: None,
            col: None,
        });
        assert!(matches!(
            open_target(&missing, &LinksConfig::default()),
            Err(OpenError::NotFound)
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Assert that `HintView` and click resolution (`hyperlink_id_at` +
    /// `detected_link_at_in_grid_with_probe`) agree on every visible cell.
    fn assert_hint_and_click_parity(
        grid: &Grid,
        ctx: &LinkContext<'_>,
        existing: &HashSet<PathBuf>,
    ) {
        let view = HintView::build_with_probe(grid, ctx, |p| existing.contains(&clean_path(p)));
        let base = grid.scrollback_len().saturating_sub(grid.scroll_offset());
        for view_row in 0..grid.rows() {
            let global = base + view_row;
            for col in 0..grid.cols() {
                let hinted = view.hit(view_row, col, 1);
                let clicked = if let Some(id) = grid.hyperlink_id_at(global, col) {
                    grid.hyperlink_uri(id).and_then(|uri| {
                        let mut prober = ProbeCache::new(
                            |p: &Path| existing.contains(&clean_path(p)),
                            MAX_PATH_PROBES,
                        );
                        resolve_osc8_uri_with_prober(uri, ctx, &mut prober)
                    })
                } else {
                    detected_link_at_in_grid_with_probe(grid, global, col, ctx, |p| {
                        existing.contains(&clean_path(p))
                    })
                };
                assert_eq!(
                    hinted,
                    clicked.is_some(),
                    "parity mismatch at view_row={view_row} (global={global}), col={col}: hinted={hinted}, clicked={clicked:?}"
                );
            }
        }
    }

    #[test]
    fn soft_wrapped_multiline_urls_paths_wide_pad_and_viewport_edges() {
        let existing: HashSet<PathBuf> = [
            "/work/repo/src/renderer/background.rs",
            "/Users/me/My Very Long Notes.md",
            "/Users/me/project/src/main.rs",
            "/work/repo/src/中文/file.rs",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect();
        let ctx = mock_ctx(Some("/work/repo"), Some("/Users/me"));
        let probe = |p: &Path| existing.contains(&clean_path(p));

        // 1. 3-line soft-wrapped URL with trailing punctuation, balanced parens,
        //    and a second URL on the same logical line.
        let mut t = crate::term::Terminal::new(24, 5, crate::theme::Theme::default());
        t.feed(
            b"see (https://en.wikipedia.org/wiki/Rust_(language)). and www.example.com/wrapped/url\r\n",
        );
        let wiki = Some(LinkTarget::Url(
            "https://en.wikipedia.org/wiki/Rust_(language)".to_string(),
        ));
        let www = Some(LinkTarget::Url(
            "https://www.example.com/wrapped/url".to_string(),
        ));
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 0, 5, &ctx, probe),
            wiki
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 1, 10, &ctx, probe),
            wiki
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 2, 1, &ctx, probe),
            wiki
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 2, 12, &ctx, probe),
            www
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 3, 5, &ctx, probe),
            www
        );
        assert_hint_and_click_parity(t.grid(), &ctx, &existing);

        // 2. Soft-wrapped local paths: :line:col, (line,col), quoted with spaces,
        //    --flag=, git diff b/, and file://.
        let mut t = crate::term::Terminal::new(20, 12, crate::theme::Theme::default());
        t.feed(b"--> src/renderer/background.rs:315:10:\r\n");
        t.feed(b"File \"/Users/me/My Very Long Notes.md\", line 1\r\n");
        t.feed(b"--cfg=b/src/renderer/background.rs(12,4)\r\n");
        t.feed(b"file:///Users/me/project/src/main.rs#L42\r\n");
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 1, 3, &ctx, probe),
            Some(LinkTarget::File(FileTarget {
                path: PathBuf::from("/work/repo/src/renderer/background.rs"),
                line: Some(315),
                col: Some(10),
            }))
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 3, 2, &ctx, probe),
            Some(LinkTarget::File(FileTarget {
                path: PathBuf::from("/Users/me/My Very Long Notes.md"),
                line: None,
                col: None,
            }))
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 6, 4, &ctx, probe),
            Some(LinkTarget::File(FileTarget {
                path: PathBuf::from("/work/repo/src/renderer/background.rs"),
                line: Some(12),
                col: Some(4),
            }))
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 8, 5, &ctx, probe),
            Some(LinkTarget::File(FileTarget {
                path: PathBuf::from("/Users/me/project/src/main.rs"),
                line: Some(42),
                col: None,
            }))
        );
        assert_hint_and_click_parity(t.grid(), &ctx, &existing);

        // 3. Wide-char margin wrap (`RowWrap::WidePad`): 13 ASCII + wide `中` in 14 cols.
        //    Col 13 is synthetic padding and must not inject a space or underline.
        let mut t = crate::term::Terminal::new(14, 4, crate::theme::Theme::default());
        t.feed("https://a.b/x中/z\r\n".as_bytes());
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::WidePad);
        let wide_url = Some(LinkTarget::Url("https://a.b/x中/z".to_string()));
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 0, 0, &ctx, probe),
            wide_url
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 0, 12, &ctx, probe),
            wide_url
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 0, 13, &ctx, probe),
            None,
            "WidePad synthetic margin cell is not part of the link"
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 1, 0, &ctx, probe),
            wide_url
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 1, 1, &ctx, probe),
            wide_url,
            "wide continuation cell resolves to lead"
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 1, 3, &ctx, probe),
            wide_url
        );
        assert_hint_and_click_parity(t.grid(), &ctx, &existing);

        // 4. Multi-line URL straddling BOTH top and bottom of a scrolled 2-row viewport.
        let mut t = crate::term::Terminal::new(10, 2, crate::theme::Theme::default());
        t.feed(b"head\r\nhttps://example.com/top-mid-bot-end\r\ntail1\r\ntail2\r\n");
        // Global rows: 0="head", 1..=4 = 4-row URL, 5="tail1", 6="tail2", 7=""
        // Scroll so viewport shows global rows 2 and 3 (middle two rows of the URL!).
        let sb = t.grid().scrollback_len();
        t.scroll_to_offset(sb - 2);
        let full = Some(LinkTarget::Url(
            "https://example.com/top-mid-bot-end".to_string(),
        ));
        let view = HintView::build_with_probe(t.grid(), &ctx, probe);
        assert_eq!(view.rows[0], vec![(0, 9)]);
        assert_eq!(view.rows[1], vec![(0, 9)]);
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 2, 4, &ctx, probe),
            full
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 3, 4, &ctx, probe),
            full
        );
        assert_hint_and_click_parity(t.grid(), &ctx, &existing);
    }

    #[test]
    fn alt_screen_never_joins_with_main_scrollback() {
        let mut t = crate::term::Terminal::new(16, 2, crate::theme::Theme::default());
        // Fill main scrollback so its last row is soft-wrapped.
        t.feed(b"https://main.example/wrapped-part\r\n\r\n");
        t.feed(b"\x1b[?1049h\x1b[Hcontinued-on-alt");
        assert!(t.is_alt());
        let ctx = LinkContext::web_only(true);
        let alt_row0 = t.grid().scrollback_len();
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), alt_row0, 2, &ctx, |_| false),
            None
        );
        assert!(HintView::build(t.grid(), true).rows[0].is_empty());
    }

    #[test]
    fn box_borders_delimit_links_and_tmux_splits_wrap_independently() {
        let existing: HashSet<PathBuf> = [PathBuf::from("/work/repo/src/renderer/background.rs")]
            .into_iter()
            .collect();
        let ctx = mock_ctx(Some("/work/repo"), Some("/Users/me"));
        let probe = |p: &Path| existing.contains(&clean_path(p));

        // 1. Single-line URL stops before box-drawing border `│`.
        let row = cells("https://a.b/x│other_pane");
        assert_eq!(
            detected_url_at(&row, 2).as_deref(),
            Some("https://a.b/x"),
            "box border must never bleed into URL"
        );

        // 2. tmux alt-screen 2-pane vertical split (`│` at col 29) drawn with CUP
        //    (RowWrap::None): left pane wraps rows 0->1, right pane wraps rows 1->2.
        let mut t = crate::term::Terminal::new(60, 4, crate::theme::Theme::default());
        t.feed(b"\x1b[?1049h");
        t.feed("\x1b[1;1Hhttps://left.example.com/aaaa│other pane text               ".as_bytes());
        t.feed("\x1b[2;1Hbbbb/path                    │https://right.example.com/cccc".as_bytes());
        t.feed("\x1b[3;1Hdone                         │dddd/end                      ".as_bytes());
        t.feed("\x1b[4;1Hsee src/renderer/backgro     │plain                         ".as_bytes());

        let base = t.grid().scrollback_len();
        let left_url = Some(LinkTarget::Url(
            "https://left.example.com/aaaabbbb/path".to_string(),
        ));
        let right_url = Some(LinkTarget::Url(
            "https://right.example.com/ccccdddd/end".to_string(),
        ));
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base, 5, &ctx, probe),
            left_url
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 1, 3, &ctx, probe),
            left_url
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 1, 35, &ctx, probe),
            right_url
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 2, 32, &ctx, probe),
            right_url
        );
        // Border column itself is never clickable.
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base, 29, &ctx, probe),
            None
        );
        assert_hint_and_click_parity(t.grid(), &ctx, &existing);

        // 3. tmux single-pane full-width 3-line CUP redraw (RowWrap::None) + split `ht`+`tps://`.
        let mut t = crate::term::Terminal::new(20, 5, crate::theme::Theme::default());
        t.feed(b"\x1b[?1049h");
        t.feed(b"\x1b[1;1Hhttps://example.com/");
        t.feed(b"\x1b[2;1Haaaaaaaaaaaaaaaaaaaa");
        t.feed(b"\x1b[3;1Hbbbb/end done       ");
        t.feed(b"\x1b[4;1Hsee prefix split: ht");
        t.feed(b"\x1b[5;1Htps://split.test/ok ");
        let base = t.grid().scrollback_len();
        let three_line = Some(LinkTarget::Url(
            "https://example.com/aaaaaaaaaaaaaaaaaaaabbbb/end".to_string(),
        ));
        for (r, c) in [(0, 2), (1, 10), (2, 5)] {
            assert_eq!(
                detected_link_at_in_grid_with_probe(t.grid(), base + r, c, &ctx, probe),
                three_line
            );
        }
        let split_url = Some(LinkTarget::Url("https://split.test/ok".to_string()));
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 3, 18, &ctx, probe),
            split_url
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 4, 4, &ctx, probe),
            split_url
        );
        assert_hint_and_click_parity(t.grid(), &ctx, &existing);
    }

    #[test]
    fn opencode_cards_boxes_scrollbars_and_indented_markdown_wrap_links() {
        let existing: HashSet<PathBuf> = [PathBuf::from("/work/repo/src/renderer/background.rs")]
            .into_iter()
            .collect();
        let ctx = mock_ctx(Some("/work/repo"), Some("/Users/me"));
        let probe = |p: &Path| existing.contains(&clean_path(p));

        // 1. Box with 1-space inner padding (`│ ... │`) + local path with :line:col.
        let mut t = crate::term::Terminal::new(34, 4, crate::theme::Theme::default());
        t.feed(b"\x1b[?1049h");
        t.feed("\x1b[1;1H│ https://example.com/boxed/lo │  ".as_bytes());
        t.feed("\x1b[2;1H│ ng/link?a=1&b=2              │  ".as_bytes());
        t.feed("\x1b[3;1H│ See src/renderer/background. │  ".as_bytes());
        t.feed("\x1b[4;1H│ rs:42:5                      │  ".as_bytes());
        let base = t.grid().scrollback_len();
        let boxed_url = Some(LinkTarget::Url(
            "https://example.com/boxed/long/link?a=1&b=2".to_string(),
        ));
        let boxed_file = Some(LinkTarget::File(FileTarget {
            path: PathBuf::from("/work/repo/src/renderer/background.rs"),
            line: Some(42),
            col: Some(5),
        }));
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base, 5, &ctx, probe),
            boxed_url
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 1, 4, &ctx, probe),
            boxed_url
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 2, 10, &ctx, probe),
            boxed_file
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 3, 4, &ctx, probe),
            boxed_file
        );
        assert_hint_and_click_parity(t.grid(), &ctx, &existing);

        // 2. opencode-style colored card (`  ┃  ...  ` with bg=card) next to a sidebar (bg=sidebar).
        let mut t = crate::term::Terminal::new(60, 4, crate::theme::Theme::default());
        t.feed(b"\x1b[?1049h");
        // Cols 0..2 default, 2..42 card bg (`┃  ...  `), 42..44 default, 44..60 sidebar bg.
        t.feed(
            "\x1b[1;1H  \x1b[48;5;236m┃  See https://github.com/org/repo/pul  \x1b[0m  \x1b[48;5;234m Sidebar        \x1b[0m"
                .as_bytes(),
        );
        t.feed(
            "\x1b[2;1H  \x1b[48;5;236m┃  l/12345/files?w=1                    \x1b[0m  \x1b[48;5;234m Session 1      \x1b[0m"
                .as_bytes(),
        );
        // 3. Alt-screen indented markdown + right-edge scrollbar glyph on row 3 only.
        t.feed("\x1b[3;1H  - https://github.com/jjunac/cometty/compare/main...fix-m █".as_bytes());
        t.feed("\x1b[4;1H    ultiline-link-click?expand=1                            ".as_bytes());
        let base = t.grid().scrollback_len();
        let card_url = Some(LinkTarget::Url(
            "https://github.com/org/repo/pull/12345/files?w=1".to_string(),
        ));
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base, 12, &ctx, probe),
            card_url
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 1, 7, &ctx, probe),
            card_url
        );
        let md_url = Some(LinkTarget::Url(
            "https://github.com/jjunac/cometty/compare/main...fix-multiline-link-click?expand=1"
                .to_string(),
        ));
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 2, 10, &ctx, probe),
            md_url
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 3, 6, &ctx, probe),
            md_url
        );
        assert_hint_and_click_parity(t.grid(), &ctx, &existing);
    }

    #[test]
    fn osc8_multiline_links_and_anti_false_positive_guards() {
        let existing: HashSet<PathBuf> = [PathBuf::from("/etc/hosts")].into_iter().collect();
        let ctx = mock_ctx(Some("/work"), Some("/Users/me"));
        let probe = |p: &Path| existing.contains(&clean_path(p));

        // 1. Multi-line OSC 8 (both soft-wrapped and explicit CRLF) resolves on every row.
        let mut t = crate::term::Terminal::new(16, 4, crate::theme::Theme::default());
        t.feed(b"\x1b]8;id=1;https://osc8.example/full\x1b\\wrapped osc8 link text\r\nexplicit line 2\x1b]8;;\x1b\\");
        let base = t.grid().scrollback_len();
        for (r, c) in [(0, 2), (1, 2), (2, 2)] {
            let id = t.grid().hyperlink_id_at(base + r, c).expect("OSC 8 id");
            assert_eq!(
                t.grid().hyperlink_uri(id),
                Some("https://osc8.example/full")
            );
        }
        assert_hint_and_click_parity(t.grid(), &ctx, &existing);

        // 2. Primary screen exact-width URL followed by hard CRLF does NOT join next row.
        let mut t = crate::term::Terminal::new(20, 3, crate::theme::Theme::default());
        t.feed(b"https://example.com/\r\nnext_word");
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::None);
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 0, 5, &ctx, probe),
            Some(LinkTarget::Url("https://example.com/".to_string()))
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), 1, 2, &ctx, probe),
            None
        );
        assert_hint_and_click_parity(t.grid(), &ctx, &existing);

        // 3. Alt-screen guards:
        //    - Stacked exact-width URLs stay separate;
        //    - URL ending with `=` DOES join a nested `https://...` query param;
        //    - Prose ending at margin before `https://...` does not eat word boundary;
        //    - `(https://example.com/a)` at margin does not swallow `next`;
        //    - Failed speculative TUI path join (`/etc/hosts` + `notes`) falls back to `/etc/hosts`.
        let mut t = crate::term::Terminal::new(24, 11, crate::theme::Theme::default());
        t.feed(b"\x1b[?1049h");
        t.feed(b"\x1b[1;1Hhttps://one.example/aaaa");
        t.feed(b"\x1b[2;1Hhttps://two.example/bbbb");
        t.feed(b"\x1b[3;1H                        ");
        t.feed(b"\x1b[4;1Hhttps://auth.test/?next=");
        t.feed(b"\x1b[5;1Hhttps://app.test/cb     ");
        t.feed(b"\x1b[6;1Hprose ending at last col");
        t.feed(b"\x1b[7;1Hhttps://three.test/ok   ");
        t.feed(b"\x1b[8;1H(https://four.test/aaaa)");
        t.feed(b"\x1b[9;1Hnext sentence           ");
        t.feed(b"\x1b[10;1Hlook right at /etc/hosts");
        t.feed(b"\x1b[11;1Hnotes follow here       ");
        let base = t.grid().scrollback_len();
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base, 4, &ctx, probe),
            Some(LinkTarget::Url("https://one.example/aaaa".to_string()))
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 1, 4, &ctx, probe),
            Some(LinkTarget::Url("https://two.example/bbbb".to_string()))
        );
        let redirect = Some(LinkTarget::Url(
            "https://auth.test/?next=https://app.test/cb".to_string(),
        ));
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 3, 4, &ctx, probe),
            redirect
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 4, 4, &ctx, probe),
            redirect
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 6, 4, &ctx, probe),
            Some(LinkTarget::Url("https://three.test/ok".to_string()))
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 7, 4, &ctx, probe),
            Some(LinkTarget::Url("https://four.test/aaaa".to_string()))
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 8, 1, &ctx, probe),
            None
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 9, 16, &ctx, probe),
            Some(LinkTarget::File(FileTarget {
                path: PathBuf::from("/etc/hosts"),
                line: None,
                col: None,
            }))
        );
        assert_hint_and_click_parity(t.grid(), &ctx, &existing);

        // 4. Short URL inside a bordered box does NOT join next line.
        let mut t = crate::term::Terminal::new(40, 2, crate::theme::Theme::default());
        t.feed(b"\x1b[?1049h");
        t.feed("\x1b[1;1H│ https://short.test/a                 │".as_bytes());
        t.feed("\x1b[2;1H│ unrelated_line                       │".as_bytes());
        let base = t.grid().scrollback_len();
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base, 5, &ctx, probe),
            Some(LinkTarget::Url("https://short.test/a".to_string()))
        );
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + 1, 5, &ctx, probe),
            None
        );
        assert_hint_and_click_parity(t.grid(), &ctx, &existing);
    }
}
