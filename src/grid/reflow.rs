//! Pure logical-line wrapping and cursor-offset mapping shared by compact
//! history projection and live-grid resize reflow.

use super::{Cell, Row, RowWrap};

/// One visual row carved out of a logical line at a target column width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VisualSlice {
    /// Start logical cell index (inclusive).
    pub start: usize,
    /// End logical cell index (exclusive).
    pub end: usize,
    /// 0-based visual sub-row index within the logical line.
    pub sub_row: usize,
    /// Wrap flag for this visual row (`Soft`, `WidePad`, or the logical line's
    /// trailing wrap on the final sub-row).
    pub wrap: RowWrap,
}

#[inline]
pub(crate) fn count_visual_rows_narrow(len: usize, cols: usize) -> usize {
    debug_assert!(cols >= 1);
    if len == 0 { 1 } else { len.div_ceil(cols) }
}

#[inline]
pub(crate) fn slice_at_narrow(
    len: usize,
    cols: usize,
    sub_row: usize,
    tail_wrap: RowWrap,
) -> VisualSlice {
    debug_assert!(cols >= 1);
    let count = count_visual_rows_narrow(len, cols);
    debug_assert!(sub_row < count);
    let start = (sub_row * cols).min(len);
    let end = (start + cols).min(len);
    let wrap = if sub_row + 1 < count {
        RowWrap::Soft
    } else {
        tail_wrap
    };
    VisualSlice {
        start,
        end,
        sub_row,
        wrap,
    }
}

#[inline]
pub(crate) fn sub_row_for_offset_narrow(len: usize, cols: usize, cell_offset: usize) -> usize {
    debug_assert!(cols >= 1);
    let count = count_visual_rows_narrow(len, cols);
    (cell_offset / cols).min(count - 1)
}

/// Iterator over `(col, width)` of non-unit-width cells (`width != 1`) in a
/// dense cell slice, sorted ascending by column.
#[inline]
pub(crate) fn dense_non_unit(cells: &[Cell]) -> impl Iterator<Item = (usize, u8)> + '_ {
    cells
        .iter()
        .enumerate()
        .filter_map(|(i, c)| (c.width != 1).then_some((i, c.width)))
}

/// Count visual rows produced when wrapping a logical line of `len` cells at
/// `cols`, given all `(col, width)` pairs where `width != 1` in ascending order.
pub(crate) fn count_visual_rows(
    len: usize,
    cols: usize,
    has_wide: bool,
    non_unit: impl Iterator<Item = (usize, u8)>,
) -> usize {
    debug_assert!(cols >= 1);
    if len == 0 {
        return 1;
    }
    if !has_wide {
        return len.div_ceil(cols);
    }
    if cols >= 2 && len <= cols {
        return 1;
    }
    let mut sub_row = 0usize;
    let mut i = 0usize;
    let mut cur_col = 0usize;

    let advance_narrow =
        |mut count: usize, i: &mut usize, cur_col: &mut usize, sub_row: &mut usize| {
            if count == 0 {
                return;
            }
            if *cur_col == cols {
                *cur_col = 0;
                *sub_row += 1;
            }
            let avail = cols - *cur_col;
            if count <= avail {
                *i += count;
                *cur_col += count;
                return;
            }
            *i += avail;
            count -= avail;
            *sub_row += 1;
            let full = (count - 1) / cols;
            *sub_row += full;
            *i += full * cols;
            count -= full * cols;
            *i += count;
            *cur_col = count;
        };

    let mut iter = non_unit.peekable();
    while let Some((col, width)) = iter.next() {
        if col < i || col >= len {
            continue;
        }
        advance_narrow(col - i, &mut i, &mut cur_col, &mut sub_row);
        let is_wide_pair =
            width == 2 && col + 1 < len && iter.peek().copied() == Some((col + 1, 0));
        if is_wide_pair {
            iter.next();
            if cols == 1 {
                if cur_col == 1 {
                    sub_row += 1;
                }
                i += 2;
                cur_col = 1;
            } else if cur_col + 2 <= cols {
                i += 2;
                cur_col += 2;
            } else {
                sub_row += 1;
                i += 2;
                cur_col = 2;
            }
        } else {
            advance_narrow(1, &mut i, &mut cur_col, &mut sub_row);
        }
    }
    advance_narrow(len - i, &mut i, &mut cur_col, &mut sub_row);
    sub_row + 1
}

/// Locate the exact [`VisualSlice`] for `target_sub_row` within a logical line.
pub(crate) fn slice_at(
    len: usize,
    cols: usize,
    has_wide: bool,
    target_sub_row: usize,
    tail_wrap: RowWrap,
    non_unit: impl Iterator<Item = (usize, u8)>,
) -> VisualSlice {
    debug_assert!(cols >= 1);
    if len == 0 {
        debug_assert_eq!(target_sub_row, 0);
        return VisualSlice {
            start: 0,
            end: 0,
            sub_row: 0,
            wrap: tail_wrap,
        };
    }
    if !has_wide {
        return slice_at_narrow(len, cols, target_sub_row, tail_wrap);
    }
    if cols >= 2 && len <= cols {
        debug_assert_eq!(target_sub_row, 0);
        return VisualSlice {
            start: 0,
            end: len,
            sub_row: 0,
            wrap: tail_wrap,
        };
    }

    let mut sub_row = 0usize;
    let mut row_start = 0usize;
    let mut i = 0usize;
    let mut cur_col = 0usize;

    let advance_narrow = |mut count: usize,
                          i: &mut usize,
                          row_start: &mut usize,
                          cur_col: &mut usize,
                          sub_row: &mut usize|
     -> Option<VisualSlice> {
        if count == 0 {
            return None;
        }
        if *cur_col == cols {
            if *sub_row == target_sub_row {
                return Some(VisualSlice {
                    start: *row_start,
                    end: *i,
                    sub_row: *sub_row,
                    wrap: RowWrap::Soft,
                });
            }
            *row_start = *i;
            *cur_col = 0;
            *sub_row += 1;
        }
        let avail = cols - *cur_col;
        if count <= avail {
            *i += count;
            *cur_col += count;
            return None;
        }
        *i += avail;
        count -= avail;
        if *sub_row == target_sub_row {
            return Some(VisualSlice {
                start: *row_start,
                end: *i,
                sub_row: *sub_row,
                wrap: RowWrap::Soft,
            });
        }
        *row_start = *i;
        *cur_col = 0;
        *sub_row += 1;
        let full = (count - 1) / cols;
        if target_sub_row < *sub_row + full {
            let k = target_sub_row - *sub_row;
            let start = *i + k * cols;
            return Some(VisualSlice {
                start,
                end: start + cols,
                sub_row: target_sub_row,
                wrap: RowWrap::Soft,
            });
        }
        *sub_row += full;
        *i += full * cols;
        *row_start = *i;
        count -= full * cols;
        *i += count;
        *cur_col = count;
        None
    };

    let mut iter = non_unit.peekable();
    while let Some((col, width)) = iter.next() {
        if col < i || col >= len {
            continue;
        }
        if let Some(hit) =
            advance_narrow(col - i, &mut i, &mut row_start, &mut cur_col, &mut sub_row)
        {
            return hit;
        }
        let is_wide_pair =
            width == 2 && col + 1 < len && iter.peek().copied() == Some((col + 1, 0));
        if is_wide_pair {
            iter.next();
            if cols == 1 {
                if cur_col == 1 {
                    if sub_row == target_sub_row {
                        return VisualSlice {
                            start: row_start,
                            end: i,
                            sub_row,
                            wrap: RowWrap::Soft,
                        };
                    }
                    row_start = i;
                    sub_row += 1;
                }
                i += 2;
                cur_col = 1;
            } else if cur_col + 2 <= cols {
                i += 2;
                cur_col += 2;
            } else {
                let wrap = if cur_col == cols - 1 {
                    RowWrap::WidePad
                } else {
                    RowWrap::Soft
                };
                if sub_row == target_sub_row {
                    return VisualSlice {
                        start: row_start,
                        end: i,
                        sub_row,
                        wrap,
                    };
                }
                row_start = i;
                sub_row += 1;
                i += 2;
                cur_col = 2;
            }
        } else if let Some(hit) =
            advance_narrow(1, &mut i, &mut row_start, &mut cur_col, &mut sub_row)
        {
            return hit;
        }
    }
    if let Some(hit) = advance_narrow(len - i, &mut i, &mut row_start, &mut cur_col, &mut sub_row) {
        return hit;
    }
    VisualSlice {
        start: row_start,
        end: len,
        sub_row,
        wrap: tail_wrap,
    }
}

/// Find the 0-based visual sub-row containing logical `cell_offset` (clamped to
/// the final sub-row when `cell_offset >= len`).
pub(crate) fn sub_row_for_offset(
    len: usize,
    cols: usize,
    has_wide: bool,
    cell_offset: usize,
    non_unit: impl Iterator<Item = (usize, u8)>,
) -> usize {
    debug_assert!(cols >= 1);
    if len == 0 {
        return 0;
    }
    if !has_wide {
        return sub_row_for_offset_narrow(len, cols, cell_offset);
    }
    if cols >= 2 && len <= cols {
        return 0;
    }

    let mut sub_row = 0usize;
    let mut i = 0usize;
    let mut cur_col = 0usize;

    let advance_narrow = |mut count: usize,
                          i: &mut usize,
                          cur_col: &mut usize,
                          sub_row: &mut usize|
     -> Option<usize> {
        if count == 0 {
            return None;
        }
        if *cur_col == cols {
            if cell_offset < *i {
                return Some(*sub_row);
            }
            *cur_col = 0;
            *sub_row += 1;
        }
        let avail = cols - *cur_col;
        if count <= avail {
            *i += count;
            *cur_col += count;
            return None;
        }
        *i += avail;
        count -= avail;
        if cell_offset < *i {
            return Some(*sub_row);
        }
        *cur_col = 0;
        *sub_row += 1;
        let full = (count - 1) / cols;
        if cell_offset < *i + full * cols {
            return Some(*sub_row + (cell_offset - *i) / cols);
        }
        *sub_row += full;
        *i += full * cols;
        count -= full * cols;
        *i += count;
        *cur_col = count;
        None
    };

    let mut iter = non_unit.peekable();
    while let Some((col, width)) = iter.next() {
        if col < i || col >= len {
            continue;
        }
        if let Some(hit) = advance_narrow(col - i, &mut i, &mut cur_col, &mut sub_row) {
            return hit;
        }
        let is_wide_pair =
            width == 2 && col + 1 < len && iter.peek().copied() == Some((col + 1, 0));
        if is_wide_pair {
            iter.next();
            if cols == 1 {
                if cur_col == 1 {
                    if cell_offset < i {
                        return sub_row;
                    }
                    sub_row += 1;
                }
                i += 2;
                cur_col = 1;
            } else if cur_col + 2 <= cols {
                i += 2;
                cur_col += 2;
            } else {
                if cell_offset < i {
                    return sub_row;
                }
                sub_row += 1;
                i += 2;
                cur_col = 2;
            }
        } else if let Some(hit) = advance_narrow(1, &mut i, &mut cur_col, &mut sub_row) {
            return hit;
        }
    }
    if let Some(hit) = advance_narrow(len - i, &mut i, &mut cur_col, &mut sub_row) {
        return hit;
    }
    sub_row
}

/// Emit every [`VisualSlice`] of a logical line in reading order.
pub(crate) fn for_each_slice(
    len: usize,
    cols: usize,
    has_wide: bool,
    tail_wrap: RowWrap,
    non_unit: impl Iterator<Item = (usize, u8)>,
    mut emit: impl FnMut(VisualSlice),
) {
    debug_assert!(cols >= 1);
    if len == 0 {
        emit(VisualSlice {
            start: 0,
            end: 0,
            sub_row: 0,
            wrap: tail_wrap,
        });
        return;
    }
    if !has_wide {
        let count = len.div_ceil(cols);
        for sub_row in 0..count {
            emit(slice_at_narrow(len, cols, sub_row, tail_wrap));
        }
        return;
    }
    if cols >= 2 && len <= cols {
        emit(VisualSlice {
            start: 0,
            end: len,
            sub_row: 0,
            wrap: tail_wrap,
        });
        return;
    }

    let mut sub_row = 0usize;
    let mut row_start = 0usize;
    let mut i = 0usize;
    let mut cur_col = 0usize;

    let advance_narrow = |mut count: usize,
                          i: &mut usize,
                          row_start: &mut usize,
                          cur_col: &mut usize,
                          sub_row: &mut usize,
                          emit: &mut dyn FnMut(VisualSlice)| {
        if count == 0 {
            return;
        }
        if *cur_col == cols {
            emit(VisualSlice {
                start: *row_start,
                end: *i,
                sub_row: *sub_row,
                wrap: RowWrap::Soft,
            });
            *row_start = *i;
            *cur_col = 0;
            *sub_row += 1;
        }
        let avail = cols - *cur_col;
        if count <= avail {
            *i += count;
            *cur_col += count;
            return;
        }
        *i += avail;
        count -= avail;
        emit(VisualSlice {
            start: *row_start,
            end: *i,
            sub_row: *sub_row,
            wrap: RowWrap::Soft,
        });
        *row_start = *i;
        *cur_col = 0;
        *sub_row += 1;
        let full = (count - 1) / cols;
        for _ in 0..full {
            let start = *i;
            *i += cols;
            emit(VisualSlice {
                start,
                end: *i,
                sub_row: *sub_row,
                wrap: RowWrap::Soft,
            });
            *sub_row += 1;
        }
        *row_start = *i;
        count -= full * cols;
        *i += count;
        *cur_col = count;
    };

    let mut iter = non_unit.peekable();
    while let Some((col, width)) = iter.next() {
        if col < i || col >= len {
            continue;
        }
        advance_narrow(
            col - i,
            &mut i,
            &mut row_start,
            &mut cur_col,
            &mut sub_row,
            &mut emit,
        );
        let is_wide_pair =
            width == 2 && col + 1 < len && iter.peek().copied() == Some((col + 1, 0));
        if is_wide_pair {
            iter.next();
            if cols == 1 {
                if cur_col == 1 {
                    emit(VisualSlice {
                        start: row_start,
                        end: i,
                        sub_row,
                        wrap: RowWrap::Soft,
                    });
                    row_start = i;
                    sub_row += 1;
                }
                i += 2;
                cur_col = 1;
            } else if cur_col + 2 <= cols {
                i += 2;
                cur_col += 2;
            } else {
                let wrap = if cur_col == cols - 1 {
                    RowWrap::WidePad
                } else {
                    RowWrap::Soft
                };
                emit(VisualSlice {
                    start: row_start,
                    end: i,
                    sub_row,
                    wrap,
                });
                row_start = i;
                sub_row += 1;
                i += 2;
                cur_col = 2;
            }
        } else {
            advance_narrow(
                1,
                &mut i,
                &mut row_start,
                &mut cur_col,
                &mut sub_row,
                &mut emit,
            );
        }
    }
    advance_narrow(
        len - i,
        &mut i,
        &mut row_start,
        &mut cur_col,
        &mut sub_row,
        &mut emit,
    );
    emit(VisualSlice {
        start: row_start,
        end: len,
        sub_row,
        wrap: tail_wrap,
    });
}

#[inline]
pub(crate) fn count_visual_rows_dense(cells: &[Cell], cols: usize) -> usize {
    let has_wide = cells.iter().any(|c| c.width != 1);
    count_visual_rows(cells.len(), cols, has_wide, dense_non_unit(cells))
}

#[inline]
pub(crate) fn slice_at_dense(
    cells: &[Cell],
    cols: usize,
    target_sub_row: usize,
    tail_wrap: RowWrap,
) -> VisualSlice {
    let has_wide = cells.iter().any(|c| c.width != 1);
    slice_at(
        cells.len(),
        cols,
        has_wide,
        target_sub_row,
        tail_wrap,
        dense_non_unit(cells),
    )
}

#[inline]
pub(crate) fn sub_row_for_offset_dense(cells: &[Cell], cols: usize, cell_offset: usize) -> usize {
    let has_wide = cells.iter().any(|c| c.width != 1);
    sub_row_for_offset(
        cells.len(),
        cols,
        has_wide,
        cell_offset,
        dense_non_unit(cells),
    )
}

#[inline]
pub(crate) fn for_each_slice_dense(
    cells: &[Cell],
    cols: usize,
    tail_wrap: RowWrap,
    emit: impl FnMut(VisualSlice),
) {
    let has_wide = cells.iter().any(|c| c.width != 1);
    for_each_slice(
        cells.len(),
        cols,
        has_wide,
        tail_wrap,
        dense_non_unit(cells),
        emit,
    );
}

/// Materialize one [`VisualSlice`] of a logical cell slice into a live `Row` of
/// exact width `cols`.
pub(crate) fn materialize_slice(
    cells: &[Cell],
    slice: VisualSlice,
    cols: usize,
    blank: &Cell,
    reuse_id: Option<(u64, u64)>,
) -> Row {
    let mut out = Vec::with_capacity(cols);
    if cols == 1 && slice.end - slice.start == 2 {
        let mut lead = cells[slice.start].clone();
        lead.width = 1;
        out.push(lead);
    } else {
        out.extend_from_slice(&cells[slice.start..slice.end]);
        out.resize(cols, blank.clone());
    }
    match reuse_id {
        Some((id, rev)) => Row::from_parts(id, rev, slice.wrap, out),
        None => {
            let mut row = Row::new(out);
            row.wrap = slice.wrap;
            row
        }
    }
}

/// Map a logical cell offset within `cells` onto `(cx, row_idx_in_out, pending_wrap)`
/// given the materialized rows `out[start_idx..]` and their corresponding `slices`.
fn map_offset_in_rows(
    cells: &[Cell],
    slices: &[VisualSlice],
    start_idx: usize,
    out: &[Row],
    cols: usize,
    offset: usize,
    auto_wrap: bool,
) -> (usize, usize, bool) {
    for (idx, &slice) in slices.iter().enumerate() {
        let row_idx = start_idx + idx;
        if offset < slice.end {
            let mut cx = if cols == 1 { 0 } else { offset - slice.start };
            if cx > 0 && cx < cols && out[row_idx][cx].width == 0 {
                cx -= 1;
            }
            return (cx, row_idx, false);
        }
    }
    let last_slice = *slices.last().expect("at least one slice");
    let last_idx = start_idx + slices.len() - 1;
    let disp = if cols == 1 && last_slice.end - last_slice.start == 2 {
        1
    } else {
        last_slice.end - last_slice.start
    };
    let col = disp.saturating_add(offset.saturating_sub(cells.len()));
    if col < cols {
        (col, last_idx, false)
    } else {
        let mut cx = cols.saturating_sub(1);
        if cx > 0 && out[last_idx][cx].width == 0 {
            cx -= 1;
        }
        let pw = auto_wrap && !cells.is_empty() && col == cols;
        (cx, last_idx, pw)
    }
}

/// Mapped cursor positions returned by [`wrap_logical_line_into`].
pub(crate) struct WrapCursors {
    pub cursor: Option<(usize, usize, bool)>,
    pub saved: Option<(usize, usize)>,
}

/// Reflow one logical line into `out` (appending `Row`s of exact width `cols`),
/// optionally returning mapped cursor and saved-cursor positions when their
/// logical offsets fall on this line.
#[allow(clippy::too_many_arguments)]
pub(crate) fn wrap_logical_line_into(
    cells: &[Cell],
    id: u64,
    revision: u64,
    cols: usize,
    blank: &Cell,
    cursor_offset: Option<usize>,
    saved_offset: Option<usize>,
    auto_wrap: bool,
    out: &mut Vec<Row>,
) -> WrapCursors {
    let start_idx = out.len();
    let mut slices = Vec::new();

    for_each_slice_dense(cells, cols, RowWrap::None, |slice| {
        let reuse = (slice.sub_row == 0).then_some((id, revision.wrapping_add(1)));
        let row = materialize_slice(cells, slice, cols, blank, reuse);
        out.push(row);
        slices.push(slice);
    });

    let cursor = cursor_offset
        .map(|co| map_offset_in_rows(cells, &slices, start_idx, out, cols, co, auto_wrap));
    let saved = saved_offset.map(|so| {
        let (sx, sy, _) = map_offset_in_rows(cells, &slices, start_idx, out, cols, so, auto_wrap);
        (sx, sy)
    });
    WrapCursors { cursor, saved }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide_cell(ch: char) -> [Cell; 2] {
        [
            Cell {
                ch,
                width: 2,
                ..Cell::default()
            },
            Cell {
                width: 0,
                ..Cell::default()
            },
        ]
    }

    fn narrow_cell(ch: char) -> Cell {
        Cell {
            ch,
            width: 1,
            ..Cell::default()
        }
    }

    #[test]
    fn wide_wrapping_matches_across_count_slice_offset_and_for_each() {
        let mut cells = Vec::new();
        cells.push(narrow_cell('a'));
        cells.extend(wide_cell('中'));
        cells.push(narrow_cell('b'));
        cells.extend(wide_cell('文'));
        cells.push(narrow_cell('c'));
        cells.push(narrow_cell('d'));
        cells.extend(wide_cell('漢'));
        // len = 10: a 中(2) b 文(2) c d 漢(2)
        for cols in 1..=12 {
            let mut slices = Vec::new();
            for_each_slice_dense(&cells, cols, RowWrap::None, |s| slices.push(s));
            assert_eq!(
                count_visual_rows_dense(&cells, cols),
                slices.len(),
                "cols={cols}"
            );
            for (idx, expected) in slices.iter().enumerate() {
                assert_eq!(expected.sub_row, idx, "cols={cols}");
                assert_eq!(
                    slice_at_dense(&cells, cols, idx, RowWrap::None),
                    *expected,
                    "cols={cols} idx={idx}"
                );
                for offset in expected.start..expected.end {
                    assert_eq!(
                        sub_row_for_offset_dense(&cells, cols, offset),
                        idx,
                        "cols={cols} offset={offset}"
                    );
                }
            }
            assert_eq!(
                sub_row_for_offset_dense(&cells, cols, cells.len() + 5),
                slices.len() - 1,
                "cols={cols} past end"
            );
        }
    }

    #[test]
    fn wide_pad_and_cols_one_slices_are_exact() {
        let mut cells = Vec::new();
        cells.push(narrow_cell('a'));
        cells.extend(wide_cell('中'));
        cells.push(narrow_cell('b'));
        // cols = 2 -> "a "(WidePad), "中"(Soft), "b "(None)
        let mut s2 = Vec::new();
        for_each_slice_dense(&cells, 2, RowWrap::None, |s| s2.push(s));
        assert_eq!(
            s2,
            vec![
                VisualSlice {
                    start: 0,
                    end: 1,
                    sub_row: 0,
                    wrap: RowWrap::WidePad,
                },
                VisualSlice {
                    start: 1,
                    end: 3,
                    sub_row: 1,
                    wrap: RowWrap::Soft,
                },
                VisualSlice {
                    start: 3,
                    end: 4,
                    sub_row: 2,
                    wrap: RowWrap::None,
                },
            ]
        );
        // cols = 1 -> "a"(Soft), "中"(Soft, slice 1..3), "b"(None)
        let mut s1 = Vec::new();
        for_each_slice_dense(&cells, 1, RowWrap::None, |s| s1.push(s));
        assert_eq!(
            s1,
            vec![
                VisualSlice {
                    start: 0,
                    end: 1,
                    sub_row: 0,
                    wrap: RowWrap::Soft,
                },
                VisualSlice {
                    start: 1,
                    end: 3,
                    sub_row: 1,
                    wrap: RowWrap::Soft,
                },
                VisualSlice {
                    start: 3,
                    end: 4,
                    sub_row: 2,
                    wrap: RowWrap::None,
                },
            ]
        );
    }

    #[test]
    fn narrow_runs_skip_multiple_full_rows_accurately() {
        // 25 ASCII + wide + 25 ASCII
        let mut cells: Vec<Cell> = (0..25).map(|_| narrow_cell('x')).collect();
        cells.extend(wide_cell('中'));
        cells.extend((0..25).map(|_| narrow_cell('y')));
        for cols in [1, 2, 3, 4, 5, 6, 7, 8, 10, 13, 25, 26, 27, 52, 80] {
            let mut slices = Vec::new();
            for_each_slice_dense(&cells, cols, RowWrap::None, |s| slices.push(s));
            assert_eq!(
                count_visual_rows_dense(&cells, cols),
                slices.len(),
                "cols={cols}"
            );
            for (idx, expected) in slices.iter().enumerate() {
                assert_eq!(
                    slice_at_dense(&cells, cols, idx, RowWrap::None),
                    *expected,
                    "cols={cols} idx={idx}"
                );
                for off in expected.start..expected.end {
                    assert_eq!(
                        sub_row_for_offset_dense(&cells, cols, off),
                        idx,
                        "cols={cols} off={off}"
                    );
                }
            }
        }
    }
}
