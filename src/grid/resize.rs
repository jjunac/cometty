//! Live-grid resize: crops/pads alternate screens and non-destructively
//! reflows the primary screen plus scrollback (wrapping math in `reflow`).

use super::{Cell, Cursor, Grid, Row, RowWrap, history, reflow};

impl Grid {
    #[allow(dead_code)]
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let _ = self.resize_with_pending_wrap(cols, rows, false);
    }

    /// Resize the grid, non-destructively reflowing primary-screen live rows
    /// and scrollback while keeping alternate-screen buffers un-reflowed.
    /// Returns the updated `pending_wrap` state for [`crate::term::Terminal`].
    pub(crate) fn resize_with_pending_wrap(
        &mut self,
        cols: usize,
        rows: usize,
        pending_wrap: bool,
    ) -> bool {
        let min_dim = self.min_dim.max(1);
        let max_dim = self.max_dim.max(min_dim);
        let (cols, rows) =
            crate::app::geometry::clamp_grid_size(cols, rows, min_dim, max_dim, self.max_cells);
        if cols == self.cols && rows == self.rows {
            return pending_wrap;
        }
        let old_cols = self.cols;
        let blank = self.blank_cell();
        let new_pending_wrap = if self.in_alt {
            // Alternate screens (vim, less, tmux) position with absolute CUP
            // and redraw on SIGWINCH: crop/pad without reflowing or touching
            // primary scrollback.
            Self::resize_alt_rows(&mut self.cells, cols, rows, &blank);
            // Reflow the saved primary screen + scrollback behind the alt
            // buffer so exiting alt or dumping scrollback sees the new layout.
            if let Some(main) = self.saved_main.as_mut() {
                let params = ReflowParams {
                    old_cols,
                    new_cols: cols,
                    new_rows: rows,
                    pending_wrap: false,
                    auto_wrap: main.wrap,
                    blank: &blank,
                    max_scrollback: self.max_scrollback,
                    max_history_bytes: self.max_history_bytes,
                    scroll_anchor: None,
                };
                Self::reflow_primary(
                    ReflowTarget {
                        scrollback: &mut self.scrollback,
                        cells: &mut main.cells,
                        cursor: &mut main.cursor,
                        saved_cursor: main.saved_cursor.as_mut(),
                        history_dropped: &mut self.history_dropped,
                    },
                    &params,
                );
            } else {
                self.scrollback.rewrap(cols);
            }
            false
        } else {
            let anchor = if self.scroll_offset > 0 {
                let sb = self.scrollback.visual_len();
                let off = self.scroll_offset.min(sb);
                if off > 0 {
                    self.scrollback.anchor_at_visual(sb - off)
                } else {
                    None
                }
            } else {
                None
            };
            let params = ReflowParams {
                old_cols,
                new_cols: cols,
                new_rows: rows,
                pending_wrap,
                auto_wrap: self.auto_wrap,
                blank: &blank,
                max_scrollback: self.max_scrollback,
                max_history_bytes: self.max_history_bytes,
                scroll_anchor: anchor,
            };
            let (pw, new_offset) = Self::reflow_primary(
                ReflowTarget {
                    scrollback: &mut self.scrollback,
                    cells: &mut self.cells,
                    cursor: &mut self.cursor,
                    saved_cursor: self.saved_cursor.as_mut(),
                    history_dropped: &mut self.history_dropped,
                },
                &params,
            );
            if let Some(off) = new_offset {
                self.scroll_offset = off.min(self.scrollback.visual_len());
            } else {
                self.scroll_offset = 0;
            }
            pw
        };
        self.cols = cols;
        self.rows = rows;
        // Resize resets scroll margins to full (DECSTBM).
        self.scroll_top = 0;
        self.scroll_bottom = rows.saturating_sub(1);
        self.scroll_offset = self.scroll_offset.min(self.scrollback.visual_len());
        self.cursor = self.cursor.clamped(cols, rows);
        // Cursor must never rest on a wide continuation: snap to the lead.
        self.snap_cursor_to_lead();
        self.saved_cursor = self.saved_cursor.map(|c| c.clamped(cols, rows));
        if let Some(main) = self.saved_main.as_mut() {
            main.scroll_top = 0;
            main.scroll_bottom = rows.saturating_sub(1);
            main.saved_cursor = main.saved_cursor.map(|c| c.clamped(cols, rows));
        }
        self.bump();
        new_pending_wrap
    }

    fn reflow_primary(
        target: ReflowTarget<'_>,
        params: &ReflowParams<'_>,
    ) -> (bool, Option<usize>) {
        let extent = active_extent(target.cells, target.cursor.y);
        // Height-only resize: no lines re-wrap, so rows move intact between
        // live storage and history without copying cell vectors.
        if params.new_cols == params.old_cols {
            Self::resize_primary_height_only(target, params, extent.preserved_blanks)
        } else {
            Self::reflow_primary_width_change(target, params, extent)
        }
    }

    fn resize_primary_height_only(
        target: ReflowTarget<'_>,
        params: &ReflowParams<'_>,
        preserved_blanks: usize,
    ) -> (bool, Option<usize>) {
        let ReflowTarget {
            scrollback,
            cells,
            cursor,
            saved_cursor,
            history_dropped,
        } = target;
        let old_rows = cells.len();
        if params.new_rows < old_rows {
            let drop_blanks = preserved_blanks.min(old_rows - params.new_rows);
            cells.truncate(old_rows - drop_blanks);
            if cells.len() > params.new_rows {
                let excess = cells.len() - params.new_rows;
                let push = excess.min(cursor.y);
                if push > 0 {
                    if params.history_disabled() {
                        cells.drain(..push);
                        *history_dropped = history_dropped.saturating_add(push as u64);
                    } else {
                        for row in cells.drain(..push) {
                            scrollback.push_live_row(row);
                        }
                    }
                    Self::enforce_history_limits(
                        scrollback,
                        params.max_scrollback,
                        params.max_history_bytes,
                        history_dropped,
                    );
                    cursor.y -= push;
                    if let Some(sc) = saved_cursor {
                        sc.y = sc.y.saturating_sub(push);
                    }
                }
                truncate_live_rows(cells, params.new_rows);
            }
        } else if params.new_rows > old_rows {
            let pull_budget = if preserved_blanks == 0 {
                params.new_rows - old_rows
            } else {
                0
            };
            let pulled_count = Self::prepend_from_scrollback(
                scrollback,
                cells,
                pull_budget,
                params.new_cols,
                params.blank,
            );
            if pulled_count > 0 {
                cursor.y += pulled_count;
                if let Some(sc) = saved_cursor {
                    sc.y = (sc.y + pulled_count).min(params.new_rows.saturating_sub(1));
                }
            }
            cells.resize_with(params.new_rows, || params.blank_row());
        }
        let new_offset = resolve_scroll_anchor(scrollback, params.scroll_anchor);
        (params.pending_wrap, new_offset)
    }

    fn reflow_primary_width_change(
        target: ReflowTarget<'_>,
        params: &ReflowParams<'_>,
        extent: ActiveExtent,
    ) -> (bool, Option<usize>) {
        // Width changed: rejoin any open logical line straddling the
        // scrollback/live boundary before updating scrollback for `new_cols`.
        let open_prefix = Self::pop_open_scrollback_prefix(
            target.scrollback,
            target.cells,
            extent.active_rows,
            params.scroll_anchor,
        );

        // Lazy O(chunks) update for all remaining scrollback lines.
        target.scrollback.rewrap(params.new_cols);

        // Group `open_prefix` + active live rows into logical lines.
        let saved_copy = target.saved_cursor.as_deref().copied();
        let logical_lines = Self::collect_logical_lines(
            target.cells,
            extent.active_rows,
            open_prefix,
            *target.cursor,
            saved_copy,
            params,
        );

        // Re-wrap all live logical lines to `new_cols`.
        let wrapped = Self::wrap_logical_lines_for_width(&logical_lines, params);

        Self::populate_primary_from_reflowed(target, params, extent, logical_lines, wrapped)
    }

    fn pop_open_scrollback_prefix(
        scrollback: &mut history::History,
        cells: &[Row],
        active_rows: usize,
        scroll_anchor: Option<(u64, usize)>,
    ) -> Option<OpenScrollbackPrefix> {
        if scrollback.open_wrap() == RowWrap::None {
            return None;
        }
        let valid_wide = scrollback.open_wrap() != RowWrap::WidePad
            || cells.first().is_some_and(row_starts_with_wide);
        if valid_wide && active_rows > 0 {
            let open_seq = scrollback.logical_next() - 1;
            let anchor_offset =
                scroll_anchor.and_then(|(seq, off)| (seq == open_seq).then_some(off));
            let (row, wrap) = scrollback.pop_back()?;
            Some(OpenScrollbackPrefix {
                row,
                wrap,
                anchor_offset,
            })
        } else {
            scrollback.close_open_line();
            None
        }
    }

    fn collect_logical_lines(
        cells: &mut Vec<Row>,
        active_rows: usize,
        open_prefix: Option<OpenScrollbackPrefix>,
        cursor: Cursor,
        saved_cursor: Option<Cursor>,
        params: &ReflowParams<'_>,
    ) -> Vec<LogicalLine> {
        let mut logical_lines: Vec<LogicalLine> = Vec::with_capacity(active_rows);
        let mut current: Option<LogicalLine> = None;
        let mut prev_wrap = RowWrap::None;
        if let Some(prefix) = open_prefix {
            let (id, revision, _, row_cells) = prefix.row.into_parts();
            current = Some(LogicalLine {
                id,
                revision,
                cells: row_cells,
                cursor_offset: None,
                saved_offset: None,
                anchor_offset: prefix.anchor_offset,
            });
            prev_wrap = prefix.wrap;
        }

        // Look ahead to check whether a `WidePad` row is still followed by a
        // wide lead on the next active row.
        cells.truncate(active_rows);
        let mut rows = std::mem::take(cells).into_iter().enumerate().peekable();
        while let Some((row_idx, row)) = rows.next() {
            if prev_wrap == RowWrap::WidePad && !row_starts_with_wide(&row) {
                if let Some(finished) = current.take() {
                    logical_lines.push(finished);
                }
                prev_wrap = RowWrap::None;
            }
            let next_wide = rows.peek().map(|(_, next)| row_starts_with_wide(next));
            let row_wrap = match next_wide {
                Some(is_wide) if row.wrap != RowWrap::WidePad || is_wide => row.wrap,
                _ => RowWrap::None,
            };
            let trimmed = row.trimmed_len();
            let row_len = row.len();
            let (id, revision, _, mut row_cells) = row.into_parts();
            let joining = current.is_some();
            let row_logical_start = current.as_ref().map_or(0, |l| l.cells.len());

            let keep = match row_wrap {
                RowWrap::Soft => row_len,
                RowWrap::WidePad => row_len.saturating_sub(1),
                RowWrap::None => {
                    if joining
                        && trimmed == 0
                        && prev_wrap == RowWrap::Soft
                        && cursor.y != row_idx
                        && row_len > 0
                    {
                        1
                    } else {
                        trimmed
                    }
                }
            };
            row_cells.truncate(keep);

            let line = current.get_or_insert_with(|| LogicalLine {
                id,
                revision,
                cells: Vec::new(),
                cursor_offset: None,
                saved_offset: None,
                anchor_offset: None,
            });
            if row_idx == cursor.y {
                let co = if params.pending_wrap {
                    row_logical_start + params.old_cols
                } else {
                    row_logical_start + cursor.x.min(params.old_cols.saturating_sub(1))
                };
                line.cursor_offset = Some(co);
            }
            if let Some(sc) = saved_cursor
                && row_idx == sc.y
            {
                line.saved_offset =
                    Some(row_logical_start + sc.x.min(params.old_cols.saturating_sub(1)));
            }
            if line.cells.is_empty() {
                line.cells = row_cells;
            } else {
                line.cells.append(&mut row_cells);
            }
            if row_wrap == RowWrap::None {
                if let Some(finished) = current.take() {
                    logical_lines.push(finished);
                }
                prev_wrap = RowWrap::None;
            } else {
                prev_wrap = row_wrap;
            }
        }
        if let Some(leftover) = current.take() {
            logical_lines.push(leftover);
        }
        logical_lines
    }

    fn wrap_logical_lines_for_width(
        logical_lines: &[LogicalLine],
        params: &ReflowParams<'_>,
    ) -> WrappedReflow {
        let mut rows: Vec<Row> = Vec::with_capacity(params.new_rows.max(logical_lines.len()));
        let mut line_spans: Vec<(usize, usize)> = Vec::with_capacity(logical_lines.len());
        let mut cursor = Cursor { x: 0, y: 0 };
        let mut pending_wrap = false;
        let mut saved_cursor: Option<Cursor> = None;
        let mut anchor_in_reflowed: Option<usize> = None;

        for line in logical_lines {
            let vstart = rows.len();
            if let Some(aoff) = line.anchor_offset {
                let sub = reflow::sub_row_for_offset_dense(&line.cells, params.new_cols, aoff);
                anchor_in_reflowed = Some(vstart + sub);
            }
            let mapped = reflow::wrap_logical_line_into(
                &line.cells,
                line.id,
                line.revision,
                params.new_cols,
                params.blank,
                line.cursor_offset,
                line.saved_offset,
                params.auto_wrap,
                &mut rows,
            );
            if let Some((cx, cy, pw)) = mapped.cursor {
                cursor = Cursor { x: cx, y: cy };
                pending_wrap = pw;
            }
            if let Some((sx, sy)) = mapped.saved {
                saved_cursor = Some(Cursor { x: sx, y: sy });
            }
            line_spans.push((vstart, rows.len()));
        }

        WrappedReflow {
            rows,
            line_spans,
            cursor,
            pending_wrap,
            saved_cursor,
            anchor_in_reflowed,
        }
    }

    fn push_reflowed_lines_to_scrollback(
        scrollback: &mut history::History,
        history_dropped: &mut u64,
        logical_lines: Vec<LogicalLine>,
        line_spans: &[(usize, usize)],
        push_count: usize,
        params: &ReflowParams<'_>,
    ) {
        if params.history_disabled() {
            *history_dropped = history_dropped.saturating_add(push_count as u64);
            return;
        }
        for (line, &(vstart, vend)) in logical_lines.into_iter().zip(line_spans) {
            if vend <= push_count {
                let row = Row::from_parts(line.id, line.revision, RowWrap::None, line.cells);
                scrollback.push_logical_line(row, RowWrap::None);
            } else if vstart < push_count {
                let kept = push_count - vstart;
                let split =
                    reflow::slice_at_dense(&line.cells, params.new_cols, kept - 1, RowWrap::None);
                let mut prefix = line.cells;
                prefix.truncate(split.end);
                let row = Row::from_parts(line.id, line.revision, RowWrap::None, prefix);
                scrollback.push_logical_line(row, split.wrap);
                break;
            } else {
                break;
            }
        }
        Self::enforce_history_limits(
            scrollback,
            params.max_scrollback,
            params.max_history_bytes,
            history_dropped,
        );
    }

    fn populate_primary_from_reflowed(
        target: ReflowTarget<'_>,
        params: &ReflowParams<'_>,
        extent: ActiveExtent,
        logical_lines: Vec<LogicalLine>,
        wrapped: WrappedReflow,
    ) -> (bool, Option<usize>) {
        let ReflowTarget {
            scrollback,
            cells,
            cursor,
            saved_cursor,
            history_dropped,
        } = target;
        let WrappedReflow {
            mut rows,
            line_spans,
            cursor: mut new_cursor,
            pending_wrap,
            saved_cursor: mut new_saved,
            anchor_in_reflowed,
        } = wrapped;

        let mut push_count = 0usize;
        if rows.len() > params.new_rows {
            let excess = rows.len() - params.new_rows;
            push_count = excess.min(new_cursor.y);
            if push_count > 0 {
                Self::push_reflowed_lines_to_scrollback(
                    scrollback,
                    history_dropped,
                    logical_lines,
                    &line_spans,
                    push_count,
                    params,
                );
                rows.drain(..push_count);
                new_cursor.y -= push_count;
                if let Some(sc) = new_saved.as_mut() {
                    sc.y = sc.y.saturating_sub(push_count);
                }
            }
            truncate_live_rows(&mut rows, params.new_rows);
        } else {
            let reflowed_rows = rows.len();
            let pull_budget = if extent.preserved_blanks == 0 {
                params.new_rows.saturating_sub(reflowed_rows)
            } else {
                extent
                    .active_rows
                    .saturating_sub(reflowed_rows)
                    .min(params.new_rows.saturating_sub(reflowed_rows))
            };
            let pulled_count = Self::prepend_from_scrollback(
                scrollback,
                &mut rows,
                pull_budget,
                params.new_cols,
                params.blank,
            );
            new_cursor.y += pulled_count;
            if let Some(sc) = new_saved.as_mut() {
                sc.y += pulled_count;
            }
            rows.resize_with(params.new_rows, || params.blank_row());
        }
        *cells = rows;

        *cursor = new_cursor;
        if let Some(sc) = saved_cursor
            && let Some(mapped) = new_saved
        {
            *sc = mapped.clamped(params.new_cols, params.new_rows);
        }

        let new_offset = resolve_reflowed_scroll_offset(
            scrollback,
            params.scroll_anchor,
            anchor_in_reflowed,
            push_count,
        );
        (pending_wrap, new_offset)
    }

    fn prepend_from_scrollback(
        scrollback: &mut history::History,
        rows: &mut Vec<Row>,
        pull_budget: usize,
        cols: usize,
        blank: &Cell,
    ) -> usize {
        if pull_budget == 0 || scrollback.is_empty() {
            return 0;
        }
        let mut pulled = Self::pull_from_scrollback(scrollback, pull_budget, cols, blank);
        let pulled_count = pulled.len();
        pulled.append(rows);
        *rows = pulled;
        pulled_count
    }

    /// Pull up to `budget` visual rows from the back of `scrollback`, returning
    /// them in chronological (oldest-first) order. If the oldest pulled logical
    /// line has more visual rows than remain in `budget`, its upper prefix is
    /// placed back onto `scrollback` as an open wrapped line.
    fn pull_from_scrollback(
        scrollback: &mut history::History,
        budget: usize,
        cols: usize,
        blank: &Cell,
    ) -> Vec<Row> {
        let mut remaining = budget;
        let mut groups: Vec<Vec<Row>> = Vec::new();
        while remaining > 0 {
            let Some((row, tail_wrap)) = scrollback.pop_back() else {
                break;
            };
            let (id, revision, _, line_cells) = row.into_parts();
            let mut slices = Vec::new();
            reflow::for_each_slice_dense(&line_cells, cols, tail_wrap, |s| slices.push(s));
            if slices.len() <= remaining {
                let mut group = Vec::with_capacity(slices.len());
                for slice in slices {
                    let reuse = (slice.sub_row == 0).then_some((id, revision));
                    group.push(reflow::materialize_slice(
                        &line_cells,
                        slice,
                        cols,
                        blank,
                        reuse,
                    ));
                }
                remaining -= group.len();
                groups.push(group);
            } else {
                let keep_in_sb = slices.len() - remaining;
                let split = slices[keep_in_sb - 1];
                let mut group = Vec::with_capacity(remaining);
                for &slice in &slices[keep_in_sb..] {
                    group.push(reflow::materialize_slice(
                        &line_cells,
                        slice,
                        cols,
                        blank,
                        None,
                    ));
                }
                let mut prefix = line_cells;
                prefix.truncate(split.end);
                scrollback.push_logical_line(
                    Row::from_parts(id, revision, RowWrap::None, prefix),
                    split.wrap,
                );
                groups.push(group);
                break;
            }
        }
        groups.into_iter().rev().flatten().collect()
    }

    pub(super) fn enforce_history_limits(
        scrollback: &mut history::History,
        max_scrollback: usize,
        max_history_bytes: usize,
        history_dropped: &mut u64,
    ) {
        if max_scrollback == 0 || max_history_bytes == 0 {
            *history_dropped = history_dropped.saturating_add(scrollback.visual_len() as u64);
            *scrollback = history::History::new(scrollback.cols());
            return;
        }
        if scrollback.bytes() > max_history_bytes {
            scrollback.seal();
            scrollback.release_unused();
        }
        while !scrollback.is_empty()
            && (scrollback.logical_len() > max_scrollback || scrollback.bytes() > max_history_bytes)
        {
            if let Some((evicted_visuals, _)) = scrollback.pop_front() {
                *history_dropped = history_dropped.saturating_add(evicted_visuals as u64);
            }
            if scrollback.bytes() > max_history_bytes {
                scrollback.release_unused();
            }
        }
        if scrollback.is_empty() || scrollback.bytes() > max_history_bytes {
            scrollback.release_unused();
        }
    }

    fn resize_alt_rows(cells: &mut Vec<Row>, cols: usize, rows: usize, blank: &Cell) {
        let shrank_rows = rows < cells.len();
        cells.truncate(rows);
        cells.resize_with(rows, || Row::new(vec![blank.clone(); cols]));
        for row in cells.iter_mut() {
            if row.len() != cols {
                row.set_wrap(RowWrap::None);
            }
            row.resize(cols, blank.clone());
            Self::fix_row_wide(row, blank);
        }
        if shrank_rows && let Some(last) = cells.last_mut() {
            last.set_wrap(RowWrap::None);
        }
    }
}

struct ReflowTarget<'a> {
    scrollback: &'a mut history::History,
    cells: &'a mut Vec<Row>,
    cursor: &'a mut Cursor,
    saved_cursor: Option<&'a mut Cursor>,
    history_dropped: &'a mut u64,
}

struct ReflowParams<'a> {
    old_cols: usize,
    new_cols: usize,
    new_rows: usize,
    pending_wrap: bool,
    auto_wrap: bool,
    blank: &'a Cell,
    max_scrollback: usize,
    max_history_bytes: usize,
    scroll_anchor: Option<(u64, usize)>,
}

impl ReflowParams<'_> {
    fn history_disabled(&self) -> bool {
        self.max_scrollback == 0 || self.max_history_bytes == 0
    }

    fn blank_row(&self) -> Row {
        Row::new(vec![self.blank.clone(); self.new_cols])
    }
}

#[derive(Clone, Copy)]
struct ActiveExtent {
    active_rows: usize,
    preserved_blanks: usize,
}

struct OpenScrollbackPrefix {
    row: Row,
    wrap: RowWrap,
    anchor_offset: Option<usize>,
}

struct LogicalLine {
    id: u64,
    revision: u64,
    cells: Vec<Cell>,
    cursor_offset: Option<usize>,
    saved_offset: Option<usize>,
    anchor_offset: Option<usize>,
}

struct WrappedReflow {
    rows: Vec<Row>,
    line_spans: Vec<(usize, usize)>,
    cursor: Cursor,
    pending_wrap: bool,
    saved_cursor: Option<Cursor>,
    anchor_in_reflowed: Option<usize>,
}

fn active_extent(cells: &[Row], cursor_y: usize) -> ActiveExtent {
    let old_rows = cells.len();
    let last_non_blank = cells
        .iter()
        .rposition(|row| row.iter().any(|c| !c.is_default_blank()));
    let last_active = if old_rows == 0 {
        0
    } else {
        cursor_y.min(old_rows - 1).max(last_non_blank.unwrap_or(0))
    };
    let active_rows = if old_rows == 0 { 0 } else { last_active + 1 };
    ActiveExtent {
        active_rows,
        preserved_blanks: old_rows.saturating_sub(active_rows),
    }
}

fn row_starts_with_wide(row: &Row) -> bool {
    row.first().is_some_and(|c| c.width == 2)
}

fn truncate_live_rows(rows: &mut Vec<Row>, new_rows: usize) {
    if rows.len() > new_rows {
        rows.truncate(new_rows);
        if let Some(last) = rows.last_mut() {
            last.set_wrap(RowWrap::None);
        }
    }
}

fn resolve_scroll_anchor(
    scrollback: &history::History,
    scroll_anchor: Option<(u64, usize)>,
) -> Option<usize> {
    let (seq, off) = scroll_anchor?;
    let vis = scrollback.visual_for_anchor(seq, off)?;
    Some(scrollback.visual_len().saturating_sub(vis))
}

fn resolve_reflowed_scroll_offset(
    scrollback: &history::History,
    scroll_anchor: Option<(u64, usize)>,
    anchor_in_reflowed: Option<usize>,
    push_count: usize,
) -> Option<usize> {
    if let Some(av) = anchor_in_reflowed {
        if av < push_count {
            let dist_from_sb_end = push_count - av;
            Some(dist_from_sb_end.min(scrollback.visual_len()))
        } else {
            Some(0)
        }
    } else {
        resolve_scroll_anchor(scrollback, scroll_anchor)
    }
}
