//! Local path candidate detection, `file://` URI parsing, `:line[:col]` /
//! `(line,col)` location suffixes, bounded existence probing, and OSC 8
//! resolution.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use super::open::sanitize_uri;
use super::types::{
    FileTarget, LinkContext, LinkTarget, MAX_PATH_PROBES, MAX_URI_CHARS, MultiDetectedLink,
    Platform, Span, claim_spans, collect_row_spans, is_box_or_block_char, is_windows_drive_path,
    span_index_range, spans_unclaimed,
};

/// Cached, bounded filesystem existence prober for one row/view scan.
pub(super) struct ProbeCache<F> {
    probe: F,
    seen: HashMap<PathBuf, bool>,
    remaining: usize,
}

impl<F: FnMut(&Path) -> bool> ProbeCache<F> {
    pub(super) fn new(probe: F, limit: usize) -> Self {
        Self {
            probe,
            seen: HashMap::new(),
            remaining: limit,
        }
    }

    pub(super) fn exists(&mut self, path: &Path) -> bool {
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
pub(super) fn fs_path_exists(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() || meta.is_dir())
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

/// Remove redundant `.` components without altering symlink semantics of `..`.
pub(super) fn clean_path(path: &Path) -> PathBuf {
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
/// Does not touch the filesystem (see [`resolve_file_uri_with_prober`]).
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
pub(super) fn resolve_file_uri_with_prober<F: FnMut(&Path) -> bool>(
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

pub(super) fn resolve_osc8_uri_with_prober<F: FnMut(&Path) -> bool>(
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

fn is_hard_path_delim(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(c, '<' | '>' | '"' | '\'' | '`' | '|' | ';')
        || is_box_or_block_char(c)
}

/// Scan unclaimed text on a row or logical line for local absolute and relative
/// file paths.
pub(super) fn scan_paths_in_haystack<F: FnMut(&Path) -> bool>(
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
                    emit_file_span(inner_start, inner.len(), target, spans, claimed, out);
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

pub(super) fn starts_like_explicit_path(s: &str, platform: Platform) -> bool {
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
pub(super) fn trim_path_token(raw: &str) -> (usize, usize) {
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
            'seg: while i < parts.len() {
                let (seg_start, seg_end) = parts[i];
                // Try attaching `:line:col` (2 extra segments) then `:line` (1 extra segment).
                for extra in [2, 1] {
                    if i + extra < parts.len()
                        && (1..=extra).all(|k| {
                            parse_pos_u32(&trimmed[parts[i + k].0..parts[i + k].1]).is_some()
                        })
                    {
                        let combined = &trimmed[seg_start..parts[i + extra].1];
                        if let Some(target) = try_resolve_path_slice(combined, ctx, prober) {
                            emit_file_span(
                                offset + seg_start,
                                combined.len(),
                                target,
                                spans,
                                claimed,
                                out,
                            );
                            i += extra + 1;
                            continue 'seg;
                        }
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
pub(super) fn split_colon_segments(s: &str, platform: Platform) -> Vec<(usize, usize)> {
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
pub(super) fn looks_like_path_candidate(raw: &str, platform: Platform) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
