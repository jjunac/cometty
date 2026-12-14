//! Grid- and row-level plain-text URL/path detection, multi-row wrapped window
//! expansion, 3-pass detection (soft-wrap, TUI pane chains, single-row),
//! click resolution, and visible [`HintView`] construction.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

use crate::grid::{Cell, Grid, RowView, RowWrap};

use super::path::{
    ProbeCache, fs_path_exists, resolve_file_uri_with_prober, resolve_osc8_uri_with_prober,
    scan_paths_in_haystack,
};
use super::types::{
    ALL_URL_PREFIXES, DetectedLink, LinkContext, LinkSpan, LinkTarget, MAX_PATH_PROBES,
    MAX_URI_CHARS, MultiDetectedLink, RowLinkSpan, Span, WEB_PREFIXES, claim_spans,
    collect_row_spans, find_prefix, is_url_char, span_index_range, spans_unclaimed,
};
use super::wrap::{pane_frame_matches, pane_step, row_could_tui_continue, shared_panes};

/// Maximum rows walked backward/forward when expanding a multi-line link.
/// Together with [`MAX_URI_CHARS`], keeps detection strictly bounded even on a
/// pathological stream of thousands of consecutive wrapped rows.
const MAX_LINK_WRAP_ROWS: usize = 128;

/// One visual row slice participating in a logical line or TUI pane chain.
#[derive(Clone, Copy, Debug)]
struct RowSegment {
    /// Index into the caller's row slice.
    row: usize,
    /// Inclusive column range included from `rows[row]`.
    col_start: usize,
    col_end: usize,
}

/// Shared mutable buffers threaded through the three passes of
/// [`detect_links_in_grid_range`].
struct GridScan<'a> {
    rows: &'a [&'a [Cell]],
    claimed: Vec<Vec<bool>>,
    in_soft_group: Vec<bool>,
    out: Vec<MultiDetectedLink>,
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
pub(super) fn detect_links_in_row_with_prober<F: FnMut(&Path) -> bool>(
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

fn mark_row_spans_claimed(row_claimed: &mut [Vec<bool>], spans: &[RowLinkSpan]) {
    for s in spans {
        if let Some(row) = row_claimed.get_mut(s.row)
            && let Some(slice) = row.get_mut(s.start..=s.end)
        {
            slice.fill(true);
        }
    }
}

/// If global row `upper` may continue a wrapped link onto `upper + 1` (either
/// via exact DECAWM soft-wrap or TUI pane geometry), return `Some(upper.len())`
/// so callers can budget expanded columns.
fn rows_continue_wrapped(grid: &Grid, upper: usize, is_alt: bool) -> Option<usize> {
    let upper_view = grid.global_line(upper)?;
    let continues = if upper_view.wrap().is_wrapped() {
        true
    } else if let Some(lower_view) = grid.global_line(upper + 1) {
        let upper_cells = upper_view.materialize();
        let lower_cells = lower_view.materialize();
        row_could_tui_continue(&upper_cells, &lower_cells, is_alt)
    } else {
        false
    };
    continues.then_some(upper_view.len())
}

/// Expand `[vis_start, vis_end)` backward and forward into adjacent wrapped
/// rows so links straddling a viewport boundary (or clicked on any row of a
/// multi-line link) still see their full prefix and suffix.
fn expand_wrapped_window(
    grid: &Grid,
    vis_start: usize,
    vis_end: usize,
    min_global: usize,
    max_global: usize,
    is_alt: bool,
) -> (usize, usize) {
    let mut scan_start = vis_start;
    let mut back_rows = 0usize;
    let mut back_cols = 0usize;
    while scan_start > min_global
        && back_rows < MAX_LINK_WRAP_ROWS
        && back_cols <= MAX_URI_CHARS + 256
    {
        let Some(cols) = rows_continue_wrapped(grid, scan_start - 1, is_alt) else {
            break;
        };
        back_cols += cols;
        back_rows += 1;
        scan_start -= 1;
    }

    let mut scan_end = vis_end;
    let mut fwd_rows = 0usize;
    let mut fwd_cols = 0usize;
    while scan_end < max_global && fwd_rows < MAX_LINK_WRAP_ROWS && fwd_cols <= MAX_URI_CHARS + 256
    {
        let Some(cols) = rows_continue_wrapped(grid, scan_end - 1, is_alt) else {
            break;
        };
        fwd_cols += cols;
        fwd_rows += 1;
        scan_end += 1;
    }

    (scan_start, scan_end)
}

/// Pass 0 (Layer 1): exact DECAWM soft-wrapped logical lines.
fn detect_soft_wrapped_pass<F: FnMut(&Path) -> bool>(
    scan: &mut GridScan<'_>,
    wraps: &[RowWrap],
    ctx: &LinkContext<'_>,
    prober: &mut ProbeCache<F>,
) {
    let window_len = scan.rows.len();
    let mut i = 0;
    while i < window_len {
        if wraps[i].is_wrapped() {
            let mut end = i;
            while end + 1 < window_len && wraps[end].is_wrapped() {
                end += 1;
            }
            let mut segs = Vec::with_capacity(end - i + 1);
            for r in i..=end {
                scan.in_soft_group[r] = true;
                let len = scan.rows[r].len();
                if len == 0 {
                    continue;
                }
                let col_end = if r < end && wraps[r] == RowWrap::WidePad {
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
            let before = scan.out.len();
            detect_links_in_segments(
                scan.rows,
                &segs,
                Some(&scan.claimed),
                ctx,
                prober,
                &mut scan.out,
            );
            for link in &scan.out[before..] {
                mark_row_spans_claimed(&mut scan.claimed, &link.spans);
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }
}

/// Pass 1 (Layer 2): TUI / tmux / opencode multi-row pane continuations on
/// non-soft-wrapped rows. Keep & claim only links that actually span 2+ rows
/// so single-row detection retains full row context and failed speculative
/// path joins still fall back cleanly to single-row matches.
fn detect_tui_pane_chains_pass<F: FnMut(&Path) -> bool>(
    scan: &mut GridScan<'_>,
    is_alt: bool,
    ctx: &LinkContext<'_>,
    prober: &mut ProbeCache<F>,
) {
    let window_len = scan.rows.len();
    for r in 0..window_len.saturating_sub(1) {
        if scan.in_soft_group[r] || scan.in_soft_group[r + 1] {
            continue;
        }
        let panes = shared_panes(scan.rows[r], scan.rows[r + 1]);
        for pane in panes {
            let Some(first_step) =
                pane_step(scan.rows[r], scan.rows[r + 1], pane, is_alt, ctx, false)
            else {
                continue;
            };
            if scan.claimed[r]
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
                && !scan.in_soft_group[cur_row + 1]
                && segs.len() < MAX_LINK_WRAP_ROWS
                && pane_frame_matches(scan.rows[cur_row], scan.rows[cur_row + 1], pane)
                && let Some(next_step) = pane_step(
                    scan.rows[cur_row],
                    scan.rows[cur_row + 1],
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
                scan.rows,
                &segs,
                Some(&scan.claimed),
                ctx,
                prober,
                &mut chain_links,
            );
            for link in chain_links {
                if link.spans.len() >= 2 {
                    mark_row_spans_claimed(&mut scan.claimed, &link.spans);
                    scan.out.push(link);
                }
            }
        }
    }
}

/// Pass 2: single-row plain-text detection for all unclaimed cells on
/// non-soft-wrapped rows.
fn detect_single_row_pass<F: FnMut(&Path) -> bool>(
    scan: &mut GridScan<'_>,
    ctx: &LinkContext<'_>,
    prober: &mut ProbeCache<F>,
) {
    for (r, row) in scan.rows.iter().enumerate() {
        if scan.in_soft_group[r] || row.is_empty() {
            continue;
        }
        let seg = [RowSegment {
            row: r,
            col_start: 0,
            col_end: row.len() - 1,
        }];
        let before = scan.out.len();
        detect_links_in_segments(
            scan.rows,
            &seg,
            Some(&scan.claimed),
            ctx,
            prober,
            &mut scan.out,
        );
        for link in &scan.out[before..] {
            mark_row_spans_claimed(&mut scan.claimed, &link.spans);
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

    let (scan_start, scan_end) =
        expand_wrapped_window(grid, vis_start, vis_end, min_global, max_global, is_alt);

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
    let row_claimed: Vec<Vec<bool>> = row_slices
        .iter()
        .map(|row| row.iter().map(|c| c.hyperlink.is_some()).collect())
        .collect();
    let mut scan = GridScan {
        rows: &row_slices,
        claimed: row_claimed,
        in_soft_group: vec![false; window_len],
        out: Vec::new(),
    };

    detect_soft_wrapped_pass(&mut scan, &window_wraps, ctx, prober);
    detect_tui_pane_chains_pass(&mut scan, is_alt, ctx, prober);
    detect_single_row_pass(&mut scan, ctx, prober);

    // Translate window-local row indices back to global row coordinates.
    for link in &mut scan.out {
        for span in &mut link.spans {
            span.row += scan_start;
        }
    }
    scan.out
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
    pub fn build(grid: &Grid, detect_urls: bool) -> Self {
        Self::build_with_probe(grid, &LinkContext::web_only(detect_urls), |_| false)
    }

    /// Build visible link runs for `grid` using `ctx` (OSC 8 hyperlinks,
    /// plain-text URLs, and existing local paths). Filesystem probes are
    /// deduplicated and capped at [`MAX_PATH_PROBES`] per build.
    pub fn build_with(grid: &Grid, ctx: &LinkContext<'_>) -> Self {
        Self::build_with_probe(grid, ctx, fs_path_exists)
    }

    /// [`Self::build_with`] with an explicit existence probe (testable seam).
    pub fn build_with_probe(
        grid: &Grid,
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
