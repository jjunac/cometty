//! A bounded dense tail and immutable compact chunks storing logical lines.
//! Row-level eviction keeps at most one partially expired front chunk (and at
//! most one partially popped back chunk after height/width growth), whose
//! complete allocation stays charged. Visual-row counts update per chunk on
//! resize without rewriting sealed payloads or allocating heap memory.

use std::collections::VecDeque;

use super::packed::{PackedChunk, PackedRowRef};
use crate::grid::reflow::{self, VisualSlice};
use crate::grid::{Row, RowWrap};

pub(super) const BATCH_ROWS: usize = 32;
pub(super) const BATCH_BYTES: usize = 256 * 1024;
/// Upper bound on a single unbroken logical line in history so a hostile
/// newline-free stream still splits, compacts, and evicts within budget.
pub(super) const MAX_LOGICAL_LINE_CELLS: usize = 16_384;

#[derive(Debug)]
struct Dense {
    rows: VecDeque<Row>,
    cell_bytes: usize,
}

#[derive(Debug)]
enum Storage {
    Dense(Dense),
    Packed {
        data: PackedChunk,
        head: usize,
        tail: usize,
    },
}

#[derive(Debug)]
struct Chunk {
    logical_first: u64,
    visual_first: u64,
    visual_len: usize,
    max_line_len: usize,
    has_wide: bool,
    sealed: bool,
    storage: Storage,
}

impl Chunk {
    #[inline]
    fn logical_len(&self) -> usize {
        match &self.storage {
            Storage::Dense(d) => d.rows.len(),
            Storage::Packed { head, tail, .. } => tail - head,
        }
    }

    #[inline]
    fn stored_row(&self, offset: usize) -> StoredRow<'_> {
        match &self.storage {
            Storage::Dense(d) => StoredRow::Dense(&d.rows[offset]),
            Storage::Packed { data, head, .. } => StoredRow::Packed(data.row(head + offset)),
        }
    }

    fn bytes(&self) -> usize {
        match &self.storage {
            Storage::Dense(d) => d.cell_bytes + d.rows.capacity() * size_of::<Row>(),
            Storage::Packed { data, .. } => data.bytes(),
        }
    }

    fn compute_visual_len(&self, cols: usize) -> usize {
        if self.max_line_len <= cols && cols >= 2 {
            return self.logical_len();
        }
        match &self.storage {
            Storage::Dense(d) => d
                .rows
                .iter()
                .map(|row| reflow::count_visual_rows_dense(row, cols))
                .sum(),
            Storage::Packed { data, head, tail } => (*head..*tail)
                .map(|i| data.row(i).count_visual_rows(cols))
                .sum(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum StoredRow<'a> {
    Dense(&'a Row),
    Packed(PackedRowRef<'a>),
}

impl<'a> StoredRow<'a> {
    #[inline]
    pub fn identity(self) -> (u64, u64) {
        match self {
            Self::Dense(row) => (row.id, row.revision),
            Self::Packed(row) => row.identity(),
        }
    }

    #[inline]
    pub fn len(self) -> usize {
        match self {
            Self::Dense(row) => row.len(),
            Self::Packed(row) => row.len(),
        }
    }

    #[inline]
    pub fn count_visual_rows(self, cols: usize) -> usize {
        match self {
            Self::Dense(row) => reflow::count_visual_rows_dense(row, cols),
            Self::Packed(row) => row.count_visual_rows(cols),
        }
    }

    #[inline]
    pub fn slice_at(self, cols: usize, sub_row: usize, tail_wrap: RowWrap) -> VisualSlice {
        match self {
            Self::Dense(row) => reflow::slice_at_dense(row, cols, sub_row, tail_wrap),
            Self::Packed(row) => row.slice_at(cols, sub_row, tail_wrap),
        }
    }

    #[inline]
    pub fn sub_row_for_offset(self, cols: usize, cell_offset: usize) -> usize {
        match self {
            Self::Dense(row) => reflow::sub_row_for_offset_dense(row, cols, cell_offset),
            Self::Packed(row) => row.sub_row_for_offset(cols, cell_offset),
        }
    }

    #[inline]
    pub fn for_each_slice(self, cols: usize, tail_wrap: RowWrap, emit: impl FnMut(VisualSlice)) {
        match self {
            Self::Dense(row) => reflow::for_each_slice_dense(row, cols, tail_wrap, emit),
            Self::Packed(row) => row.for_each_slice(cols, tail_wrap, emit),
        }
    }
}

#[derive(Debug)]
pub(in crate::grid) struct History {
    chunks: VecDeque<Chunk>,
    cols: usize,
    logical_len: usize,
    logical_next: u64,
    visual_len: usize,
    visual_next: u64,
    open_wrap: RowWrap,
    chunk_bytes: usize,
    // Dense buffers released together by sealing are consumed by subsequent
    // live rows. Both pools have hard bounds and are charged to history.
    spare_rows: Vec<Row>,
    spare_bytes: usize,
    empty_rows: VecDeque<Row>,
    reusable: Option<PackedChunk>,
}

impl Default for History {
    fn default() -> Self {
        Self::new(1)
    }
}

impl History {
    pub fn new(cols: usize) -> Self {
        Self {
            chunks: VecDeque::new(),
            cols: cols.max(1),
            logical_len: 0,
            logical_next: 0,
            visual_len: 0,
            visual_next: 0,
            open_wrap: RowWrap::None,
            chunk_bytes: 0,
            spare_rows: Vec::new(),
            spare_bytes: 0,
            empty_rows: VecDeque::new(),
            reusable: None,
        }
    }

    /// Total visual rows in history at the current column width.
    #[inline]
    pub fn visual_len(&self) -> usize {
        self.visual_len
    }

    /// Total stored logical lines in history.
    #[inline]
    pub fn logical_len(&self) -> usize {
        self.logical_len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.logical_len == 0
    }

    #[inline]
    pub fn cols(&self) -> usize {
        self.cols
    }

    #[inline]
    pub fn open_wrap(&self) -> RowWrap {
        self.open_wrap
    }

    #[inline]
    pub fn logical_next(&self) -> u64 {
        self.logical_next
    }

    pub fn bytes(&self) -> usize {
        self.chunk_bytes
            + self.chunks.capacity() * size_of::<Chunk>()
            + self.spare_bytes
            + self.spare_rows.capacity() * size_of::<Row>()
            + self.empty_rows.capacity() * size_of::<Row>()
            + self.reusable.as_ref().map_or(0, PackedChunk::bytes)
    }

    fn chunk_index_for_visual(&self, target: u64) -> usize {
        let mut low = 0;
        let mut high = self.chunks.len();
        while low < high {
            let mid = low + (high - low) / 2;
            let chunk = &self.chunks[mid];
            if chunk.visual_first + chunk.visual_len as u64 <= target {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low
    }

    fn chunk_index_for_logical(&self, logical_seq: u64) -> Option<usize> {
        if self.chunks.is_empty() {
            return None;
        }
        let mut low = 0;
        let mut high = self.chunks.len();
        while low < high {
            let mid = low + (high - low) / 2;
            let chunk = &self.chunks[mid];
            if chunk.logical_first + chunk.logical_len() as u64 <= logical_seq {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        let chunk = self.chunks.get(low)?;
        (logical_seq >= chunk.logical_first
            && logical_seq < chunk.logical_first + chunk.logical_len() as u64)
            .then_some(low)
    }

    pub(super) fn get_visual(&self, visual_idx: usize) -> Option<(StoredRow<'_>, VisualSlice)> {
        if visual_idx >= self.visual_len {
            return None;
        }
        let target = self.visual_next - self.visual_len as u64 + visual_idx as u64;
        let chunk_idx = self.chunk_index_for_visual(target);
        let chunk = &self.chunks[chunk_idx];
        let is_last_chunk = chunk_idx + 1 == self.chunks.len();
        let mut offset = (target - chunk.visual_first) as usize;

        if chunk.max_line_len <= self.cols && self.cols >= 2 {
            let row = chunk.stored_row(offset);
            let is_very_last = is_last_chunk && offset + 1 == chunk.logical_len();
            let wrap = if is_very_last {
                self.open_wrap
            } else {
                RowWrap::None
            };
            return Some((
                row,
                VisualSlice {
                    start: 0,
                    end: row.len(),
                    sub_row: 0,
                    wrap,
                },
            ));
        }

        let lines = chunk.logical_len();
        for li in 0..lines {
            let row = chunk.stored_row(li);
            let vlen = row.count_visual_rows(self.cols);
            if offset < vlen {
                let is_very_last = is_last_chunk && li + 1 == lines;
                let tail_wrap = if is_very_last {
                    self.open_wrap
                } else {
                    RowWrap::None
                };
                return Some((row, row.slice_at(self.cols, offset, tail_wrap)));
            }
            offset -= vlen;
        }
        unreachable!("visual_idx within chunk.visual_len")
    }

    /// Visit visual rows in `start..end.min(self.visual_len)` sequentially in
    /// linear time without repeating chunk searches per row.
    pub(super) fn for_each_visual_row<'a>(
        &'a self,
        start: usize,
        end: usize,
        mut f: impl FnMut(usize, StoredRow<'a>, VisualSlice),
    ) {
        let end = end.min(self.visual_len);
        if start >= end {
            return;
        }
        let base_visual = self.visual_next - self.visual_len as u64;
        let start_chunk = self.chunk_index_for_visual(base_visual + start as u64);
        let mut cur_visual = (self.chunks[start_chunk].visual_first - base_visual) as usize;

        for ci in start_chunk..self.chunks.len() {
            if cur_visual >= end {
                break;
            }
            let chunk = &self.chunks[ci];
            let is_last_chunk = ci + 1 == self.chunks.len();
            let lines = chunk.logical_len();

            if chunk.max_line_len <= self.cols && self.cols >= 2 {
                let first_line = start.saturating_sub(cur_visual);
                cur_visual += first_line;
                for li in first_line..lines {
                    if cur_visual >= end {
                        break;
                    }
                    let row = chunk.stored_row(li);
                    let is_very_last = is_last_chunk && li + 1 == lines;
                    let wrap = if is_very_last {
                        self.open_wrap
                    } else {
                        RowWrap::None
                    };
                    f(
                        cur_visual,
                        row,
                        VisualSlice {
                            start: 0,
                            end: row.len(),
                            sub_row: 0,
                            wrap,
                        },
                    );
                    cur_visual += 1;
                }
                continue;
            }

            for li in 0..lines {
                if cur_visual >= end {
                    break;
                }
                let row = chunk.stored_row(li);
                if cur_visual < start {
                    let vlen = row.count_visual_rows(self.cols);
                    if cur_visual + vlen <= start {
                        cur_visual += vlen;
                        continue;
                    }
                }
                let is_very_last = is_last_chunk && li + 1 == lines;
                let tail_wrap = if is_very_last {
                    self.open_wrap
                } else {
                    RowWrap::None
                };
                row.for_each_slice(self.cols, tail_wrap, |slice| {
                    if cur_visual >= start && cur_visual < end {
                        f(cur_visual, row, slice);
                    }
                    cur_visual += 1;
                });
            }
        }
    }

    /// Capture `(logical_seq, cell_offset)` of visual row `visual_idx` before a
    /// resize so `scroll_offset` can be restored onto the same line afterwards.
    pub fn anchor_at_visual(&self, visual_idx: usize) -> Option<(u64, usize)> {
        if visual_idx >= self.visual_len {
            return None;
        }
        let target = self.visual_next - self.visual_len as u64 + visual_idx as u64;
        let chunk_idx = self.chunk_index_for_visual(target);
        let chunk = &self.chunks[chunk_idx];
        let mut offset = (target - chunk.visual_first) as usize;

        if chunk.max_line_len <= self.cols && self.cols >= 2 {
            return Some((chunk.logical_first + offset as u64, 0));
        }
        for li in 0..chunk.logical_len() {
            let row = chunk.stored_row(li);
            let vlen = row.count_visual_rows(self.cols);
            if offset < vlen {
                let slice = row.slice_at(self.cols, offset, RowWrap::None);
                return Some((chunk.logical_first + li as u64, slice.start));
            }
            offset -= vlen;
        }
        None
    }

    /// Resolve a previously captured `(logical_seq, cell_offset)` anchor to its
    /// current visual row index in `0..self.visual_len`.
    pub fn visual_for_anchor(&self, logical_seq: u64, cell_offset: usize) -> Option<usize> {
        let chunk_idx = self.chunk_index_for_logical(logical_seq)?;
        let chunk = &self.chunks[chunk_idx];
        let base_visual = self.visual_next - self.visual_len as u64;
        let line_in_chunk = (logical_seq - chunk.logical_first) as usize;
        let mut visual = (chunk.visual_first - base_visual) as usize;

        if chunk.max_line_len <= self.cols && self.cols >= 2 {
            return Some(visual + line_in_chunk);
        }
        for li in 0..line_in_chunk {
            visual += chunk.stored_row(li).count_visual_rows(self.cols);
        }
        let row = chunk.stored_row(line_in_chunk);
        Some(visual + row.sub_row_for_offset(self.cols, cell_offset))
    }

    /// Update visual-row counts across all chunks for `cols` without rewriting
    /// sealed payloads or allocating heap memory.
    pub fn rewrap(&mut self, cols: usize) {
        let cols = cols.max(1);
        if cols == self.cols {
            return;
        }
        self.cols = cols;
        let mut cursor = 0u64;
        for chunk in &mut self.chunks {
            chunk.visual_first = cursor;
            let vlen = chunk.compute_visual_len(cols);
            chunk.visual_len = vlen;
            cursor += vlen as u64;
        }
        self.visual_len = cursor as usize;
        self.visual_next = cursor;
    }

    /// Archive a live physical row (width `self.cols`), appending onto an open
    /// wrapped logical line when `open_wrap != None` or starting a new line.
    /// Returns the emptied input `Row` buffer when appended into an existing
    /// open line so the caller can recycle it immediately.
    pub fn push_live_row(&mut self, mut row: Row) -> Option<Row> {
        let wrap = row.wrap;
        if self.open_wrap != RowWrap::None {
            if self.open_wrap == RowWrap::WidePad && !row.first().is_some_and(|c| c.width == 2) {
                self.close_open_line();
            } else {
                let incoming_len = match wrap {
                    RowWrap::Soft => row.len(),
                    RowWrap::WidePad => row.len().saturating_sub(1),
                    RowWrap::None => {
                        let t = row.trimmed_len();
                        if t == 0 && self.open_wrap == RowWrap::Soft && !row.is_empty() {
                            1
                        } else {
                            t
                        }
                    }
                };
                let incoming_extra_bytes: usize = row[..incoming_len]
                    .iter()
                    .map(|c| c.extra.as_ref().map_or(0, String::capacity))
                    .sum();
                let incoming_est_bytes = incoming_len
                    .saturating_mul(size_of::<crate::grid::Cell>())
                    .saturating_add(incoming_extra_bytes);

                // If preceding closed lines in the same dense tail would push
                // the chunk past BATCH_BYTES, compact them first so the open
                // line gets its own fresh tail chunk.
                let split_before_append = self.chunks.back().is_some_and(|chunk| {
                    matches!(
                        &chunk.storage,
                        Storage::Dense(d)
                            if d.rows.len() > 1
                                && d.cell_bytes.saturating_add(incoming_est_bytes) > BATCH_BYTES
                    )
                });
                if split_before_append {
                    self.seal();
                }

                let exceeds_cap = self.chunks.back().is_none_or(|chunk| match &chunk.storage {
                    Storage::Dense(d) => d.rows.back().is_none_or(|last| {
                        last.len().saturating_add(incoming_len) > MAX_LOGICAL_LINE_CELLS
                            || last.bytes().saturating_add(incoming_est_bytes) > BATCH_BYTES
                    }),
                    Storage::Packed { .. } => true,
                });

                if exceeds_cap {
                    self.close_open_line();
                } else {
                    row.truncate_raw(incoming_len);
                    let chunk = self.chunks.back_mut().expect("open tail chunk");
                    self.chunk_bytes -= chunk.bytes();
                    let Storage::Dense(dense) = &mut chunk.storage else {
                        unreachable!("open tail is always dense")
                    };
                    let last = dense.rows.back_mut().expect("open tail row");
                    let old_row_bytes = last.bytes();
                    let old_vlen = reflow::count_visual_rows_dense(last, self.cols);
                    last.append_cells_from(&mut row);
                    let new_row_bytes = last.bytes();
                    let new_vlen = reflow::count_visual_rows_dense(last, self.cols);
                    dense.cell_bytes = dense.cell_bytes - old_row_bytes + new_row_bytes;
                    chunk.max_line_len = chunk.max_line_len.max(last.len());
                    chunk.has_wide |= last.has_wide();
                    chunk.visual_len = chunk.visual_len - old_vlen + new_vlen;
                    self.visual_len = self.visual_len - old_vlen + new_vlen;
                    self.visual_next = self.visual_next - old_vlen as u64 + new_vlen as u64;
                    let should_seal = wrap == RowWrap::None
                        && (dense.rows.len() == BATCH_ROWS || dense.cell_bytes >= BATCH_BYTES);
                    self.chunk_bytes += chunk.bytes();
                    self.open_wrap = wrap;
                    if should_seal {
                        self.seal();
                    }
                    return Some(row);
                }
            }
        }

        // Start a brand-new logical line.
        let keep = match wrap {
            RowWrap::Soft => row.len(),
            RowWrap::WidePad => row.len().saturating_sub(1),
            RowWrap::None => row.trimmed_len(),
        };
        row.truncate_raw(keep);
        row.wrap = RowWrap::None;
        self.push_logical_line(row, wrap);
        None
    }

    /// Push a logical line directly onto the back of history, setting the
    /// boundary wrap state (`open_wrap`) relative to `live[0]`. Oversized
    /// lines split cleanly at `MAX_LOGICAL_LINE_CELLS` on cluster boundaries.
    pub fn push_logical_line(&mut self, row: Row, wrap: RowWrap) {
        debug_assert_eq!(self.open_wrap, RowWrap::None);
        if row.len() > MAX_LOGICAL_LINE_CELLS {
            let (id, revision, _, mut cells) = row.into_parts();
            let mut first = true;
            while cells.len() > MAX_LOGICAL_LINE_CELLS {
                let mut split = MAX_LOGICAL_LINE_CELLS;
                if cells.get(split).is_some_and(|c| c.width == 0) && split > 1 {
                    split -= 1;
                }
                let rest = cells.split_off(split);
                let piece = if first {
                    first = false;
                    Row::from_parts(id, revision, RowWrap::None, cells)
                } else {
                    Row::new(cells)
                };
                self.push_bounded_logical_line(piece, RowWrap::None);
                cells = rest;
            }
            let tail = if first {
                Row::from_parts(id, revision, RowWrap::None, cells)
            } else {
                Row::new(cells)
            };
            self.push_bounded_logical_line(tail, wrap);
            return;
        }
        self.push_bounded_logical_line(row, wrap);
    }

    fn push_bounded_logical_line(&mut self, mut row: Row, wrap: RowWrap) {
        debug_assert_eq!(self.open_wrap, RowWrap::None);
        row.wrap = RowWrap::None;
        let bytes = row.bytes();
        let line_len = row.len();
        let has_wide = row.has_wide();
        let vlen = reflow::count_visual_rows_dense(&row, self.cols);
        let fits = self.chunks.back().is_some_and(|chunk| {
            !chunk.sealed
                && matches!(
                    &chunk.storage,
                    Storage::Dense(d)
                        if d.rows.len() < BATCH_ROWS
                            && d.cell_bytes.saturating_add(bytes) <= BATCH_BYTES
                )
        });
        if !fits {
            self.seal();
            let chunk = Chunk {
                logical_first: self.logical_next,
                visual_first: self.visual_next,
                visual_len: 0,
                max_line_len: 0,
                has_wide: false,
                sealed: false,
                storage: Storage::Dense(Dense {
                    rows: std::mem::take(&mut self.empty_rows),
                    cell_bytes: 0,
                }),
            };
            self.chunk_bytes += chunk.bytes();
            self.chunks.push_back(chunk);
        }
        let chunk = self.chunks.back_mut().expect("history tail");
        self.chunk_bytes -= chunk.bytes();
        let Storage::Dense(dense) = &mut chunk.storage else {
            unreachable!()
        };
        dense.cell_bytes += bytes;
        dense.rows.push_back(row);
        chunk.max_line_len = chunk.max_line_len.max(line_len);
        chunk.has_wide |= has_wide;
        chunk.visual_len += vlen;
        let should_seal = wrap == RowWrap::None
            && (dense.rows.len() == BATCH_ROWS || dense.cell_bytes >= BATCH_BYTES);
        self.chunk_bytes += chunk.bytes();
        self.logical_len += 1;
        self.logical_next += 1;
        self.visual_len += vlen;
        self.visual_next += vlen as u64;
        self.open_wrap = wrap;
        if should_seal {
            self.seal();
        }
    }

    /// Break any pending wrap link between the bottom of scrollback and
    /// `live[0]` (e.g. when `live[0]` is erased, cleared, or rotated).
    pub fn close_open_line(&mut self) {
        if self.open_wrap == RowWrap::None {
            return;
        }
        self.open_wrap = RowWrap::None;
        let should_seal = self.chunks.back().is_some_and(|chunk| {
            !chunk.sealed
                && matches!(
                    &chunk.storage,
                    Storage::Dense(d)
                        if d.rows.len() >= BATCH_ROWS || d.cell_bytes >= BATCH_BYTES
                )
        });
        if should_seal {
            self.seal();
        }
    }

    pub fn seal(&mut self) {
        let Some(chunk) = self.chunks.back().filter(|c| !c.sealed) else {
            return;
        };
        let Storage::Dense(dense) = &chunk.storage else {
            return;
        };
        // Keep an open logical line (still continuing onto `live[0]`) in an
        // unsealed dense tail; pack any preceding closed lines first.
        let open_row = if self.open_wrap != RowWrap::None {
            if dense.rows.len() <= 1 {
                return;
            }
            let chunk = self.chunks.back_mut().unwrap();
            self.chunk_bytes -= chunk.bytes();
            let Storage::Dense(dense) = &mut chunk.storage else {
                unreachable!()
            };
            let row = dense.rows.pop_back().expect("open tail row");
            let vlen = reflow::count_visual_rows_dense(&row, self.cols);
            dense.cell_bytes -= row.bytes();
            chunk.visual_len -= vlen;
            self.chunk_bytes += chunk.bytes();
            Some((row, vlen))
        } else {
            None
        };

        self.seal_closed_back();

        if let Some((row, vlen)) = open_row {
            let prev = self.chunks.back().expect("sealed prefix chunk");
            let logical_first = prev.logical_first + prev.logical_len() as u64;
            let visual_first = prev.visual_first + prev.visual_len as u64;
            let bytes = row.bytes();
            let max_line_len = row.len();
            let has_wide = row.has_wide();
            let mut rows = std::mem::take(&mut self.empty_rows);
            rows.push_back(row);
            let tail = Chunk {
                logical_first,
                visual_first,
                visual_len: vlen,
                max_line_len,
                has_wide,
                sealed: false,
                storage: Storage::Dense(Dense {
                    rows,
                    cell_bytes: bytes,
                }),
            };
            self.chunk_bytes += tail.bytes();
            self.chunks.push_back(tail);
        }
    }

    fn seal_closed_back(&mut self) {
        let Some(chunk) = self.chunks.back_mut().filter(|c| !c.sealed) else {
            return;
        };
        chunk.sealed = true;
        let Storage::Dense(dense) = &chunk.storage else {
            return;
        };
        let _timing = crate::perf::measure(crate::perf::Metric::HistorySeal);
        // Do not duplicate a giant cluster or exceptionally wide row just to
        // discover it is incompressible. The ordinary batch's source is bounded.
        if dense.cell_bytes > BATCH_BYTES {
            return;
        }
        let Some(estimate) = PackedChunk::estimate(&dense.rows) else {
            return;
        };
        // Marginal savings are not worth slowing high-entropy Unicode/style
        // data. Keep at least one eighth of the original allocation saved.
        if estimate.bytes() > chunk.bytes() - chunk.bytes() / 8 {
            return;
        }
        let mut packed = self.reusable.take().unwrap_or_default();
        if packed.bytes() > estimate.bytes().saturating_mul(2) {
            packed = PackedChunk::default();
        }
        packed.pack(&dense.rows, &estimate);
        if packed.bytes() > chunk.bytes() - chunk.bytes() / 8 {
            // An oversized reusable allocation must never turn a saving into
            // extra retained memory. Keep dense storage in this rare case.
            return;
        }
        let packed_len = packed.len();
        let old_bytes = chunk.bytes();
        let Storage::Dense(mut old) = std::mem::replace(
            &mut chunk.storage,
            Storage::Packed {
                data: packed,
                head: 0,
                tail: packed_len,
            },
        ) else {
            unreachable!()
        };
        self.chunk_bytes = self.chunk_bytes - old_bytes + chunk.bytes();
        for mut row in old.rows.drain(..) {
            row.clear(); // free tails, keep only reusable cell capacity
            let bytes = row.bytes();
            if self.spare_rows.len() < BATCH_ROWS
                && self.spare_bytes.saturating_add(bytes) <= BATCH_BYTES
            {
                self.spare_rows.push(row);
                self.spare_bytes += bytes;
            }
        }
        self.empty_rows = old.rows;
    }

    pub fn take_spare(&mut self) -> Option<Row> {
        let row = self.spare_rows.pop()?;
        self.spare_bytes -= row.bytes();
        Some(row)
    }

    /// Evict the oldest logical line from the front of history, returning
    /// `(evicted_visual_rows, recycled_dense_row)`.
    pub fn pop_front(&mut self) -> Option<(usize, Option<Row>)> {
        let chunk = self.chunks.front_mut()?;
        let old_bytes = chunk.bytes();
        let evicted_vlen = chunk.stored_row(0).count_visual_rows(self.cols);
        let row = match &mut chunk.storage {
            Storage::Dense(d) => {
                let row = d.rows.pop_front().expect("nonempty history chunk");
                d.cell_bytes -= row.bytes();
                Some(row)
            }
            Storage::Packed { head, .. } => {
                *head += 1;
                None
            }
        };
        chunk.logical_first += 1;
        chunk.visual_first += evicted_vlen as u64;
        chunk.visual_len -= evicted_vlen;
        self.logical_len -= 1;
        self.visual_len -= evicted_vlen;
        if chunk.logical_len() == 0 {
            let chunk = self.chunks.pop_front().unwrap();
            self.chunk_bytes -= old_bytes;
            match chunk.storage {
                Storage::Packed { mut data, .. } => {
                    data.clear();
                    if data.bytes() <= BATCH_BYTES {
                        self.reusable = Some(data);
                    }
                }
                Storage::Dense(d) => self.empty_rows = d.rows,
            }
        } else {
            self.chunk_bytes = self.chunk_bytes - old_bytes + chunk.bytes();
        }
        if self.chunks.is_empty() {
            self.open_wrap = RowWrap::None;
        }
        Some((evicted_vlen, row))
    }

    /// Pull the newest logical line back off the end of history (used when
    /// resize widens/grows or rejoins an open wrapped boundary line).
    pub fn pop_back(&mut self) -> Option<(Row, RowWrap)> {
        let chunk = self.chunks.back_mut()?;
        let old_bytes = chunk.bytes();
        let wrap = std::mem::replace(&mut self.open_wrap, RowWrap::None);
        let row = match &mut chunk.storage {
            Storage::Dense(d) => {
                let row = d.rows.pop_back().expect("nonempty history chunk");
                d.cell_bytes -= row.bytes();
                row
            }
            Storage::Packed { data, tail, .. } => {
                *tail -= 1;
                data.row(*tail).to_owned_row()
            }
        };
        let popped_vlen = reflow::count_visual_rows_dense(&row, self.cols);
        chunk.visual_len -= popped_vlen;
        self.logical_len -= 1;
        self.logical_next -= 1;
        self.visual_len -= popped_vlen;
        self.visual_next -= popped_vlen as u64;
        if chunk.logical_len() == 0 {
            let chunk = self.chunks.pop_back().unwrap();
            self.chunk_bytes -= old_bytes;
            match chunk.storage {
                Storage::Packed { mut data, .. } => {
                    data.clear();
                    if data.bytes() <= BATCH_BYTES {
                        self.reusable = Some(data);
                    }
                }
                Storage::Dense(d) => self.empty_rows = d.rows,
            }
        } else {
            self.chunk_bytes = self.chunk_bytes - old_bytes + chunk.bytes();
        }
        Some((row, wrap))
    }

    pub fn discard_spares(&mut self) {
        self.spare_rows = Vec::new();
        self.spare_bytes = 0;
        self.empty_rows = VecDeque::new();
        self.reusable = None;
    }

    pub fn release_unused(&mut self) {
        self.discard_spares();
        if self.is_empty() {
            self.chunks = VecDeque::new();
        } else {
            self.chunks.shrink_to_fit();
        }
    }

    #[cfg(test)]
    pub fn storage_addresses(&self) -> Vec<usize> {
        self.chunks
            .iter()
            .map(|c| match &c.storage {
                Storage::Dense(d) => d.rows.front().unwrap().as_ptr() as usize,
                Storage::Packed { data, .. } => data.storage_address(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Cell;

    fn assert_accounting(history: &History) {
        assert_eq!(
            history.chunk_bytes,
            history.chunks.iter().map(Chunk::bytes).sum::<usize>()
        );
        assert_eq!(
            history.logical_len,
            history.chunks.iter().map(Chunk::logical_len).sum::<usize>()
        );
        assert_eq!(
            history.visual_len,
            history.chunks.iter().map(|c| c.visual_len).sum::<usize>()
        );
        for (i, c) in history.chunks.iter().enumerate() {
            assert!(c.logical_len() > 0);
            assert_eq!(c.visual_len, c.compute_visual_len(history.cols));
            if let Some(next) = history.chunks.get(i + 1) {
                assert_eq!(c.logical_first + c.logical_len() as u64, next.logical_first);
                assert_eq!(c.visual_first + c.visual_len as u64, next.visual_first);
            }
        }
        if let Some(back) = history.chunks.back() {
            assert_eq!(
                back.logical_first + back.logical_len() as u64,
                history.logical_next
            );
            assert_eq!(
                back.visual_first + back.visual_len as u64,
                history.visual_next
            );
        }
        if history.open_wrap != RowWrap::None {
            let back = history.chunks.back().expect("open tail exists");
            assert!(!back.sealed);
            assert!(matches!(back.storage, Storage::Dense(_)));
        }
        assert_eq!(
            history.spare_bytes,
            history.spare_rows.iter().map(Row::bytes).sum::<usize>()
        );
        assert!(history.spare_bytes <= BATCH_BYTES);
        assert!(history.spare_rows.len() <= BATCH_ROWS);
        assert!(history.empty_rows.is_empty());
    }

    #[test]
    fn chunks_are_bounded_by_rows_and_bytes() {
        let mut history = History::new(128);
        for _ in 0..100 {
            history.push_logical_line(Row::new(vec![Cell::default(); 128]), RowWrap::None);
        }
        assert_eq!(history.chunks.len(), 4);
        for chunk in history.chunks.iter().take(3) {
            assert!(matches!(chunk.storage, Storage::Packed { .. }));
            assert_eq!(chunk.logical_len(), BATCH_ROWS);
        }
        assert_accounting(&history);

        let mut history = History::new(1024);
        let width = BATCH_BYTES / size_of::<Cell>() / 3;
        for _ in 0..7 {
            history.push_logical_line(Row::new(vec![Cell::default(); width]), RowWrap::None);
        }
        assert_eq!(history.chunks.len(), 3);
        for chunk in history.chunks.iter().take(2) {
            assert_eq!(chunk.logical_len(), 3);
        }
        assert_accounting(&history);

        let mut history = History::new(10);
        for _ in 0..2 {
            history.push_logical_line(
                Row::new(vec![Cell {
                    extra: Some("x".repeat(BATCH_BYTES / 2 - size_of::<Cell>())),
                    ..Cell::default()
                }]),
                RowWrap::None,
            );
        }
        assert!(
            history.chunks[0].sealed,
            "seal at the exact cumulative source-byte bound"
        );
        assert_eq!(history.chunks[0].logical_len(), 2);
        assert_accounting(&history);
    }

    #[test]
    fn partial_front_eviction_and_back_pop_preserve_identities_and_accounting() {
        let mut history = History::new(160);
        let mut ids = VecDeque::new();
        for n in 0..70 {
            let row = Row::new(vec![
                Cell {
                    ch: char::from(b'a' + n % 26),
                    ..Cell::default()
                };
                160
            ]);
            ids.push_back(row.id);
            history.push_logical_line(row, RowWrap::None);
        }
        // Rewrap narrower so every line becomes 4 visual rows, verify front & back ops.
        history.rewrap(40);
        assert_eq!(history.visual_len(), 70 * 4);
        assert_accounting(&history);

        // Pop 5 from the back (crosses from dense tail into a packed chunk).
        for _ in 0..10 {
            let expected_id = ids.pop_back().unwrap();
            let (row, wrap) = history.pop_back().unwrap();
            assert_eq!(row.id, expected_id);
            assert_eq!(wrap, RowWrap::None);
            assert_accounting(&history);
        }
        // Pop remaining from front.
        let first_bytes = history.chunks[0].bytes();
        let remaining = ids.len();
        for n in 0..remaining {
            for (index, id) in ids.iter().enumerate() {
                assert_eq!(history.get_visual(index * 4).unwrap().0.identity().0, *id);
            }
            assert!(history.get_visual(ids.len() * 4).is_none());
            let (evicted_visuals, _) = history.pop_front().unwrap();
            assert_eq!(evicted_visuals, 4);
            ids.pop_front();
            if n < BATCH_ROWS - 1 {
                assert_eq!(history.chunks[0].bytes(), first_bytes);
            }
            assert_accounting(&history);
        }
        history.release_unused();
        assert_eq!(history.bytes(), 0);
    }

    #[test]
    fn open_tail_joins_wrapped_rows_and_seals_preceding_closed_lines_cleanly() {
        let mut history = History::new(5);
        for _ in 0..10 {
            history.push_live_row(Row::new(vec![
                Cell {
                    ch: 'x',
                    ..Cell::default()
                };
                5
            ]));
        }
        let mut soft = Row::new(vec![
            Cell {
                ch: 'a',
                ..Cell::default()
            };
            5
        ]);
        soft.set_wrap(RowWrap::Soft);
        history.push_live_row(soft);
        assert_eq!(history.open_wrap(), RowWrap::Soft);
        assert_eq!(history.logical_len(), 11);
        assert_eq!(history.visual_len(), 11);

        // Explicit seal compacts the 10 closed lines while keeping the open line dense.
        history.seal();
        assert_eq!(history.chunks.len(), 2);
        assert!(history.chunks[0].sealed);
        assert!(!history.chunks[1].sealed);
        assert_accounting(&history);

        // Closing piece appends onto the open line without adding a logical line.
        let closing = Row::new(vec![
            Cell {
                ch: 'b',
                ..Cell::default()
            };
            5
        ]);
        assert!(history.push_live_row(closing).is_some());
        assert_eq!(history.open_wrap(), RowWrap::None);
        assert_eq!(history.logical_len(), 11);
        assert_eq!(history.visual_len(), 12);
        assert_accounting(&history);

        // Widening to 10 unwraps the joined 10-cell line back into 1 visual row!
        history.rewrap(10);
        assert_eq!(history.visual_len(), 11);
        assert_accounting(&history);
    }

    #[test]
    fn mixed_special_formats_keep_row_eviction_and_pool_accounting_exact() {
        let mut history = History::new(256);
        let mut expected = VecDeque::new();
        for batch in 0..4 {
            for _ in 0..3 {
                let mut cells = vec![Cell::default(); 256];
                cells[0].ch = 'é';
                cells[0].extra = Some(if batch % 2 == 0 {
                    "\u{301}".into()
                } else {
                    "x".repeat(usize::from(u16::MAX))
                });
                cells[1].ch = 'z';
                let row = Row::new(cells);
                expected.push_back((row.id, row.to_vec()));
                history.push_logical_line(row, RowWrap::None);
            }
            history.seal();
        }
        assert!(
            history
                .chunks
                .iter()
                .all(|chunk| matches!(chunk.storage, Storage::Packed { .. }))
        );
        while !expected.is_empty() {
            for (index, (id, cells)) in expected.iter().enumerate() {
                let (StoredRow::Packed(row), _) = history.get_visual(index).unwrap() else {
                    panic!("both record formats must stay packed");
                };
                assert_eq!(row.identity().0, *id);
                for (col, cell) in cells.iter().enumerate() {
                    assert_eq!(row.get(col), crate::grid::CellRef::from(cell));
                }
            }
            let bytes = history.chunks[0].bytes();
            let partial = history.chunks[0].logical_len() > 1;
            history.pop_front().unwrap();
            expected.pop_front();
            if partial {
                assert_eq!(history.chunks[0].bytes(), bytes);
            }
            assert_accounting(&history);
        }
        history.release_unused();
        assert_eq!(history.bytes(), 0);
    }

    #[test]
    fn oversized_rows_and_incompressible_batches_stay_dense_without_giant_copy() {
        let huge = "x".repeat(BATCH_BYTES + 1);
        let row = Row::new(vec![Cell {
            extra: Some(huge),
            ..Cell::default()
        }]);
        let mut history = History::new(80);
        let counts =
            crate::perf_bench::allocation_stats(|| history.push_logical_line(row, RowWrap::None));
        assert!(
            counts.largest_request < 4096,
            "oversized tail is moved, not copied"
        );
        assert!(matches!(
            history.get_visual(0).unwrap().0,
            StoredRow::Dense(_)
        ));
        assert!(history.chunks[0].sealed);

        // Full Unicode/attribute diversity saves too little to justify the
        // extra lookup work. The adaptive path retains the batch losslessly.
        let mut id = 0;
        for i in 0..BATCH_ROWS {
            let row = Row::new(
                (0..80)
                    .map(|col| Cell {
                        ch: '🦀',
                        extra: Some("漢".repeat(32)),
                        width: 2,
                        fg: crate::theme::Color::Rgb(crate::theme::Rgb::new(col, i as u8, 1)),
                        ..Cell::default()
                    })
                    .collect(),
            );
            if i == 0 {
                id = row.id;
            }
            history.push_logical_line(row, RowWrap::None);
        }
        assert!(matches!(
            history.get_visual(1).unwrap().0,
            StoredRow::Dense(_)
        ));
        assert_eq!(history.get_visual(1).unwrap().0.identity().0, id);
        assert_accounting(&history);
    }
}
