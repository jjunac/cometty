//! TUI / tmux / opencode multi-row pane continuation heuristics for links
//! wrapped across CUP-positioned rows (where `RowWrap::Soft` is absent).

use crate::grid::Cell;

use super::path::{
    looks_like_path_candidate, parse_location_suffix, split_colon_segments,
    starts_like_explicit_path, trim_path_token,
};
use super::types::{
    ALL_URL_PREFIXES, LinkContext, Platform, WEB_PREFIXES, find_prefix, is_box_or_block_char,
    is_url_char,
};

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

/// Shared horizontal content bounds `[raw_left, raw_right]` (inclusive) for a
/// TUI pane across two adjacent visual rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PaneBounds {
    pub(super) raw_left: usize,
    pub(super) raw_right: usize,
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
pub(super) struct PaneStep {
    pub(super) a_end: usize,
    pub(super) b_start: usize,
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
pub(super) fn shared_panes(row_a: &[Cell], row_b: &[Cell]) -> Vec<PaneBounds> {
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

pub(super) fn pane_frame_matches(row_a: &[Cell], row_b: &[Cell], pane: PaneBounds) -> bool {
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

pub(super) fn row_could_tui_continue(row_a: &[Cell], row_b: &[Cell], is_alt: bool) -> bool {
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

pub(super) fn pane_step(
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
