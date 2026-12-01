//! Lossless, independently addressable variable-length logical lines in one
//! bounded compact chunk. ASCII columns need one byte and no glyph records. A
//! trailing run of narrow spaces needs no text bytes at all; styles still cover
//! every stored column. Sparse records preserve the original boundaries and
//! widths of all nontrivial clusters without re-segmenting on decode.

use std::collections::VecDeque;

use crate::grid::cell::CellStyle;
use crate::grid::reflow::{self, VisualSlice};
use crate::grid::{CellRef, Row, RowWrap};

// Lower 30 bits of `PackedRow::text_cols_and_flags` hold `text_cols`
// (< 2^30); bit 30 records whether any cell in the line has `width != 1` so
// unit-width lines wrap in O(1) without inspecting specials. Keeps `PackedRow`
// at 32 bytes.
const TEXT_COLS_BITS: u32 = 30;
const TEXT_COLS_MASK: u32 = (1 << TEXT_COLS_BITS) - 1;
const HAS_WIDE_BIT: u32 = 1 << TEXT_COLS_BITS;

#[derive(Debug)]
struct PackedRow {
    id: u64,
    revision: u64,
    text_start: u32,
    text_cols_and_flags: u32,
    /// Cumulative logical cell count through this line (indexes into `styles`).
    cell_end: u32,
    /// Cumulative special-record count through this line.
    special_end: u32,
}

impl PackedRow {
    #[inline]
    fn text_cols(&self) -> u32 {
        self.text_cols_and_flags & TEXT_COLS_MASK
    }

    #[inline]
    fn has_wide(&self) -> bool {
        self.text_cols_and_flags & HAS_WIDE_BIT != 0
    }
}

#[derive(Clone, Copy, Debug)]
struct Special {
    col: u32,
    start: u32,
    end: u32,
    width: u8,
    extra: bool,
}

// Most bounded batches fit 13-bit columns and 16-bit text offsets. Keep
// the original record for exceptional cluster tails, widths or direct callers;
// neither narrowing nor decoding may infer grapheme boundaries or cell widths.
const NARROW_COL_BITS: u32 = 13;
const NARROW_COL_MASK: u16 = (1 << NARROW_COL_BITS) - 1;
const NARROW_EXTRA: u16 = 1 << 15;

#[derive(Clone, Copy, Debug)]
struct NarrowSpecial {
    col_flags: u16,
    start: u16,
    end: u16,
}

impl From<Special> for NarrowSpecial {
    fn from(special: Special) -> Self {
        debug_assert!(special.col <= u32::from(NARROW_COL_MASK));
        debug_assert!(special.width <= 3);
        debug_assert!(special.start <= u32::from(u16::MAX));
        debug_assert!(special.end <= u32::from(u16::MAX));
        Self {
            col_flags: special.col as u16
                | (u16::from(special.width) << NARROW_COL_BITS)
                | if special.extra { NARROW_EXTRA } else { 0 },
            start: special.start as u16,
            end: special.end as u16,
        }
    }
}

// Specialize packing/decoding by format instead of dispatching again for each
// current/previous record. Both formats share the same access rules.
trait SpecialRecord: Copy + From<Special> {
    fn col(self) -> u32;
    fn width(self) -> u8;
    fn unpack(self) -> Special;
}

impl SpecialRecord for NarrowSpecial {
    #[inline]
    fn col(self) -> u32 {
        u32::from(self.col_flags & NARROW_COL_MASK)
    }

    #[inline]
    fn width(self) -> u8 {
        ((self.col_flags >> NARROW_COL_BITS) & 3) as u8
    }

    #[inline]
    fn unpack(self) -> Special {
        Special {
            col: self.col(),
            start: u32::from(self.start),
            end: u32::from(self.end),
            width: self.width(),
            extra: self.col_flags & NARROW_EXTRA != 0,
        }
    }
}

impl SpecialRecord for Special {
    #[inline]
    fn col(self) -> u32 {
        self.col
    }

    #[inline]
    fn width(self) -> u8 {
        self.width
    }

    #[inline]
    fn unpack(self) -> Special {
        self
    }
}

#[derive(Debug)]
enum Specials {
    Narrow(Vec<NarrowSpecial>),
    Wide(Vec<Special>),
}

impl Default for Specials {
    fn default() -> Self {
        Self::Narrow(Vec::new())
    }
}

impl Specials {
    fn reserve_exact(&mut self, count: usize, narrow: bool) {
        // clear() has already emptied the old records. Retain just one format's
        // buffer, not an uncharged second pool after a format transition.
        debug_assert_eq!(self.len(), 0);
        match self {
            Self::Narrow(records) if narrow => records.reserve_exact(count),
            Self::Wide(records) if !narrow => records.reserve_exact(count),
            _ => {
                *self = if narrow {
                    Self::Narrow(Vec::with_capacity(count))
                } else {
                    Self::Wide(Vec::with_capacity(count))
                };
            }
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Narrow(records) => records.len(),
            Self::Wide(records) => records.len(),
        }
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Narrow(records) => records.capacity() * size_of::<NarrowSpecial>(),
            Self::Wide(records) => records.capacity() * size_of::<Special>(),
        }
    }

    fn clear(&mut self) {
        match self {
            Self::Narrow(records) => records.clear(),
            Self::Wide(records) => records.clear(),
        }
    }

    fn lower_bound(&self, start: usize, end: usize, col: usize) -> usize {
        let range = start..end;
        start
            + match self {
                Self::Narrow(records) => {
                    records[range].partition_point(|s| (s.col() as usize) < col)
                }
                Self::Wide(records) => records[range].partition_point(|s| (s.col as usize) < col),
            }
    }

    fn non_unit_iter(&self, start: usize, end: usize) -> NonUnitWidths<'_> {
        match self {
            Self::Narrow(records) => NonUnitWidths::Narrow(records[start..end].iter()),
            Self::Wide(records) => NonUnitWidths::Wide(records[start..end].iter()),
        }
    }
}

enum NonUnitWidths<'a> {
    Narrow(std::slice::Iter<'a, NarrowSpecial>),
    Wide(std::slice::Iter<'a, Special>),
}

impl Iterator for NonUnitWidths<'_> {
    type Item = (usize, u8);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Narrow(iter) => loop {
                let s = *iter.next()?;
                let w = s.width();
                if w != 1 {
                    return Some((s.col() as usize, w));
                }
            },
            Self::Wide(iter) => loop {
                let s = *iter.next()?;
                if s.width != 1 {
                    return Some((s.col as usize, s.width));
                }
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct StyleRun {
    end: u32,
    style: CellStyle,
}

// Most scrolling batches have only one/two styles. Retain their already-scanned
// runs in bounded stack scratch rather than extracting/comparing every style a
// second time while packing. Diverse batches keep the old dense/adaptive path.
const PREFLIGHT_STYLES: usize = 64;

pub(super) struct Estimate {
    rows: usize,
    text: usize,
    special: usize,
    narrow: bool,
    styles: usize,
    ends: [u32; super::storage::BATCH_ROWS],
    has_wide: [bool; super::storage::BATCH_ROWS],
    runs: [Option<StyleRun>; PREFLIGHT_STYLES],
}

impl Default for Estimate {
    fn default() -> Self {
        Self {
            rows: 0,
            text: 0,
            special: 0,
            narrow: true,
            styles: 0,
            ends: [0; super::storage::BATCH_ROWS],
            has_wide: [false; super::storage::BATCH_ROWS],
            runs: [None; PREFLIGHT_STYLES],
        }
    }
}

impl Estimate {
    pub fn bytes(&self) -> usize {
        self.rows * size_of::<PackedRow>()
            + self.text
            + self.special
                * if self.narrow {
                    size_of::<NarrowSpecial>()
                } else {
                    size_of::<Special>()
                }
            + self.styles * size_of::<StyleRun>()
    }
}

#[derive(Debug, Default)]
pub(super) struct PackedChunk {
    rows: Vec<PackedRow>,
    text: String,
    special: Specials,
    styles: Vec<StyleRun>,
}

fn text_cols(row: &Row) -> usize {
    row.iter()
        .rposition(|c| c.ch != ' ' || c.width != 1 || c.extra.is_some())
        .map_or(0, |col| col + 1)
}

fn special(c: &crate::grid::Cell) -> bool {
    !c.ch.is_ascii() || c.width != 1 || c.extra.is_some()
}

impl PackedChunk {
    pub fn estimate(rows: &VecDeque<Row>) -> Option<Estimate> {
        if rows.is_empty() || rows.len() > super::storage::BATCH_ROWS {
            return None;
        }
        let mut estimate = Estimate {
            rows: rows.len(),
            narrow: true,
            ..Estimate::default()
        };
        let mut last_style = None;
        let mut total_cells: usize = 0;
        let mut max_len: usize = 0;
        for (index, row) in rows.iter().enumerate() {
            if row.len() > TEXT_COLS_MASK as usize {
                return None;
            }
            total_cells = total_cells.checked_add(row.len())?;
            max_len = max_len.max(row.len());
            let end = text_cols(row);
            estimate.ends[index] = end as u32;
            let mut has_wide = false;
            for (col, c) in row.iter().enumerate() {
                let style = CellStyle::from(c);
                let column = (total_cells - row.len() + col) as u32;
                if last_style != Some(style) {
                    if let Some(Some(last)) = estimate
                        .styles
                        .checked_sub(1)
                        .and_then(|i| estimate.runs.get_mut(i))
                    {
                        last.end = column;
                    }
                    if let Some(run) = estimate.runs.get_mut(estimate.styles) {
                        *run = Some(StyleRun { end: 0, style });
                    }
                    estimate.styles += 1;
                    last_style = Some(style);
                }
                has_wide |= c.width != 1;
                if col < end {
                    estimate.text = estimate
                        .text
                        .checked_add(c.ch.len_utf8())?
                        .checked_add(c.extra.as_ref().map_or(0, |s| s.len()))?;
                    estimate.special += usize::from(special(c));
                    estimate.narrow &= c.width <= 3;
                }
            }
            estimate.has_wide[index] = has_wide;
        }
        let total_cells_u32 = u32::try_from(total_cells).ok()?;
        if let Some(Some(last)) = estimate
            .styles
            .checked_sub(1)
            .and_then(|i| estimate.runs.get_mut(i))
        {
            last.end = total_cells_u32;
        }
        u32::try_from(estimate.text).ok()?;
        estimate.narrow &=
            max_len <= usize::from(NARROW_COL_MASK) + 1 && estimate.text <= usize::from(u16::MAX);
        Some(estimate)
    }

    pub fn pack(&mut self, rows: &VecDeque<Row>, estimate: &Estimate) {
        self.clear();
        self.rows.reserve_exact(estimate.rows);
        self.text.reserve_exact(estimate.text);
        self.special
            .reserve_exact(estimate.special, estimate.narrow);
        self.styles.reserve_exact(estimate.styles);
        if estimate.styles <= PREFLIGHT_STYLES {
            self.styles.extend(
                estimate.runs[..estimate.styles]
                    .iter()
                    .map(|r| r.expect("preflight style")),
            );
        } else {
            let mut column = 0u32;
            for row in rows {
                for c in row.iter() {
                    column += 1;
                    let style = CellStyle::from(c);
                    if let Some(last) = self.styles.last_mut().filter(|r| r.style == style) {
                        last.end = column;
                    } else {
                        self.styles.push(StyleRun { end: column, style });
                    }
                }
            }
        }
        match &mut self.special {
            Specials::Narrow(specials) => {
                Self::pack_rows(rows, estimate, &mut self.rows, &mut self.text, specials);
            }
            Specials::Wide(specials) => {
                Self::pack_rows(rows, estimate, &mut self.rows, &mut self.text, specials);
            }
        }
    }

    fn pack_rows<S: SpecialRecord>(
        rows: &VecDeque<Row>,
        estimate: &Estimate,
        records: &mut Vec<PackedRow>,
        text: &mut String,
        specials: &mut Vec<S>,
    ) {
        let mut cell_end = 0u32;
        for (index, row) in rows.iter().enumerate() {
            cell_end += row.len() as u32;
            let text_cols = estimate.ends[index];
            let flags = if estimate.has_wide[index] {
                HAS_WIDE_BIT
            } else {
                0
            };
            let text_start = text.len() as u32;
            for (col, c) in row[..text_cols as usize].iter().enumerate() {
                let start = text.len() as u32;
                text.push(c.ch);
                if let Some(extra) = &c.extra {
                    text.push_str(extra);
                }
                if special(c) {
                    specials.push(S::from(Special {
                        col: col as u32,
                        start,
                        end: text.len() as u32,
                        width: c.width,
                        extra: c.extra.is_some(),
                    }));
                }
            }
            records.push(PackedRow {
                id: row.id,
                revision: row.revision,
                text_start,
                text_cols_and_flags: text_cols | flags,
                cell_end,
                special_end: specials.len() as u32,
            });
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn bytes(&self) -> usize {
        self.rows.capacity() * size_of::<PackedRow>()
            + self.text.capacity()
            + self.special.bytes()
            + self.styles.capacity() * size_of::<StyleRun>()
    }

    pub fn clear(&mut self) {
        self.rows.clear();
        self.text.clear();
        self.special.clear();
        self.styles.clear();
    }

    pub fn row(&self, index: usize) -> PackedRowRef<'_> {
        PackedRowRef { chunk: self, index }
    }

    #[cfg(test)]
    pub fn storage_address(&self) -> usize {
        self.rows.as_ptr() as usize
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PackedRowRef<'a> {
    chunk: &'a PackedChunk,
    index: usize,
}

/// Forward scans advance through runs once, rather than binary-searching each
/// column. Random access and reverse trimming remain independently indexed.
#[derive(Default)]
pub(super) struct Cursor {
    special: usize,
    style: usize,
}

impl<'a> PackedRowRef<'a> {
    #[inline]
    fn cell_start(self) -> usize {
        if self.index == 0 {
            0
        } else {
            self.chunk.rows[self.index - 1].cell_end as usize
        }
    }

    #[inline]
    fn special_start(self) -> usize {
        if self.index == 0 {
            0
        } else {
            self.chunk.rows[self.index - 1].special_end as usize
        }
    }

    #[inline]
    fn special_end(self) -> usize {
        self.chunk.rows[self.index].special_end as usize
    }

    #[inline]
    pub fn identity(self) -> (u64, u64) {
        let row = &self.chunk.rows[self.index];
        (row.id, row.revision)
    }

    #[inline]
    pub fn len(self) -> usize {
        self.chunk.rows[self.index].cell_end as usize - self.cell_start()
    }

    #[inline]
    pub fn has_wide(self) -> bool {
        self.chunk.rows[self.index].has_wide()
    }

    /// Every stored byte is one narrow column; the omitted suffix is spaces.
    /// Search can consume this directly without decoding cells or style runs.
    #[inline]
    pub fn ascii_text(self) -> Option<&'a str> {
        let row = &self.chunk.rows[self.index];
        (self.special_start() == self.special_end()).then(|| {
            &self.chunk.text
                [row.text_start as usize..row.text_start as usize + row.text_cols() as usize]
        })
    }

    #[inline]
    fn non_unit_widths(self) -> NonUnitWidths<'a> {
        self.chunk
            .special
            .non_unit_iter(self.special_start(), self.special_end())
    }

    #[inline]
    pub fn count_visual_rows(self, cols: usize) -> usize {
        reflow::count_visual_rows(self.len(), cols, self.has_wide(), self.non_unit_widths())
    }

    #[inline]
    pub fn slice_at(self, cols: usize, target_sub_row: usize, tail_wrap: RowWrap) -> VisualSlice {
        reflow::slice_at(
            self.len(),
            cols,
            self.has_wide(),
            target_sub_row,
            tail_wrap,
            self.non_unit_widths(),
        )
    }

    #[inline]
    pub fn sub_row_for_offset(self, cols: usize, cell_offset: usize) -> usize {
        reflow::sub_row_for_offset(
            self.len(),
            cols,
            self.has_wide(),
            cell_offset,
            self.non_unit_widths(),
        )
    }

    #[inline]
    pub fn for_each_slice(self, cols: usize, tail_wrap: RowWrap, emit: impl FnMut(VisualSlice)) {
        reflow::for_each_slice(
            self.len(),
            cols,
            self.has_wide(),
            tail_wrap,
            self.non_unit_widths(),
            emit,
        );
    }

    /// Materialize this logical line back into an owned `Row`, preserving its
    /// logical `(id, revision)` (used when pulling lines back onto the live
    /// screen during resize).
    pub fn to_owned_row(self) -> Row {
        let (id, revision) = self.identity();
        let len = self.len();
        let mut cells = Vec::with_capacity(len);
        if len > 0 {
            let mut cursor = self.cursor_at(0);
            for col in 0..len {
                cells.push(self.get_next(col, &mut cursor).to_cell());
            }
        }
        Row::from_parts(id, revision, RowWrap::None, cells)
    }

    pub fn cursor_at(self, col: usize) -> Cursor {
        let special_start = self.special_start();
        let special_end = self.special_end();
        let special = if col == 0 {
            special_start
        } else {
            self.chunk
                .special
                .lower_bound(special_start, special_end, col)
        };
        let style = self
            .chunk
            .styles
            .partition_point(|r| (r.end as usize) <= self.cell_start() + col);
        Cursor { special, style }
    }

    pub fn get(self, col: usize) -> CellRef<'a> {
        let mut cursor = self.cursor_at(col);
        self.get_next(col, &mut cursor)
    }

    #[inline]
    pub fn get_next(self, col: usize, cursor: &mut Cursor) -> CellRef<'a> {
        match &self.chunk.special {
            Specials::Narrow(specials) => self.get_next_with(col, cursor, specials),
            Specials::Wide(specials) => self.get_next_with(col, cursor, specials),
        }
    }

    fn get_next_with<S: SpecialRecord>(
        self,
        col: usize,
        cursor: &mut Cursor,
        specials: &[S],
    ) -> CellRef<'a> {
        let row = &self.chunk.rows[self.index];
        let special_start = self.special_start();
        let special_end = self.special_end();
        while cursor.special < special_end && (specials[cursor.special].col() as usize) < col {
            cursor.special += 1;
        }
        let column = self.cell_start() + col;
        while self.chunk.styles[cursor.style].end as usize <= column {
            cursor.style += 1;
        }
        let style = self.chunk.styles[cursor.style].style;
        if col >= row.text_cols() as usize {
            return CellRef {
                ch: ' ',
                extra: None,
                width: 1,
                style,
            };
        }
        if cursor.special < special_end
            && let s = specials[cursor.special].unpack()
            && s.col as usize == col
        {
            let text = &self.chunk.text[s.start as usize..s.end as usize];
            let ch = text.chars().next().expect("stored cluster lead");
            return CellRef {
                ch,
                extra: s.extra.then(|| &text[ch.len_utf8()..]),
                width: s.width,
                style,
            };
        }
        let offset = if cursor.special > special_start {
            let previous = specials[cursor.special - 1].unpack();
            previous.end as usize + col - previous.col as usize - 1
        } else {
            row.text_start as usize + col
        };
        CellRef {
            ch: self.chunk.text.as_bytes()[offset] as char,
            extra: None,
            width: 1,
            style,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::{Cell, UnderlineStyle};
    use crate::theme::{Color, Rgb};

    fn assert_round_trip(packed: &PackedChunk, rows: &VecDeque<Row>) {
        for (index, original) in rows.iter().enumerate() {
            let row = packed.row(index);
            assert_eq!(row.identity(), (original.id, original.revision));
            assert_eq!(row.len(), original.len());
            assert_eq!(row.has_wide(), original.has_wide());
            let mut cursor = row.cursor_at(0);
            for (col, cell) in original.iter().enumerate() {
                assert_eq!(row.get(col), CellRef::from(cell), "row {index}, col {col}");
                assert_eq!(
                    row.get_next(col, &mut cursor),
                    CellRef::from(cell),
                    "scan row {index}, col {col}"
                );
            }
            for col in (0..original.len()).rev() {
                assert_eq!(row.get(col), CellRef::from(&original[col]));
            }
            let owned = row.to_owned_row();
            assert_eq!(owned.id, original.id);
            assert_eq!(owned.revision, original.revision);
            assert_eq!(owned.as_ref(), original.as_ref());
        }
    }

    #[test]
    fn narrow_records_keep_empty_tails_continuations_variable_lengths_and_ascii_rows_exact() {
        assert_eq!(size_of::<NarrowSpecial>(), 6);
        assert_eq!(
            size_of::<PackedRow>(),
            32,
            "PackedRow must stay 32 bytes with variable-length logical lines"
        );
        let r0 = Row::new(vec![
            Cell {
                ch: 'é',
                extra: Some(String::new()),
                ..Cell::default()
            },
            Cell {
                ch: 'a',
                ..Cell::default()
            },
            Cell {
                ch: '中',
                width: 2,
                ..Cell::default()
            },
            Cell {
                width: 0,
                ..Cell::default()
            },
            Cell {
                ch: 'z',
                ..Cell::default()
            },
        ]);
        let r2 = Row::new(vec![
            Cell {
                ch: 'x',
                ..Cell::default()
            };
            9
        ]);
        let rows = VecDeque::from([
            r0,
            Row::new(Vec::new()),
            r2,
            Row::new(vec![
                Cell {
                    ch: '\0',
                    ..Cell::default()
                };
                5
            ]),
        ]);
        let estimate = PackedChunk::estimate(&rows).unwrap();
        assert!(estimate.narrow);
        let mut packed = PackedChunk::default();
        packed.pack(&rows, &estimate);
        assert!(matches!(packed.special, Specials::Narrow(_)));
        assert_eq!(packed.bytes(), estimate.bytes());
        assert!(packed.row(0).has_wide());
        assert!(!packed.row(1).has_wide());
        assert!(!packed.row(2).has_wide());
        assert!(!packed.row(3).has_wide());
        assert_eq!(packed.row(1).ascii_text(), Some(""));
        assert_eq!(packed.row(2).ascii_text(), Some("xxxxxxxxx"));
        assert_eq!(packed.row(3).ascii_text(), Some("\0\0\0\0\0"));
        assert_round_trip(&packed, &rows);
    }

    #[test]
    fn sparse_non_unit_wrap_matches_dense_across_widths() {
        let mut cells = vec![
            Cell {
                ch: 'a',
                ..Cell::default()
            },
            Cell {
                ch: 'é',
                ..Cell::default()
            },
            Cell {
                ch: '中',
                width: 2,
                ..Cell::default()
            },
            Cell {
                width: 0,
                ..Cell::default()
            },
            Cell {
                ch: 'b',
                ..Cell::default()
            },
            Cell {
                ch: '文',
                width: 2,
                ..Cell::default()
            },
            Cell {
                width: 0,
                ..Cell::default()
            },
        ];
        cells.extend((0..10).map(|_| Cell {
            ch: 'z',
            ..Cell::default()
        }));
        let rows = VecDeque::from([Row::new(cells.clone())]);
        let estimate = PackedChunk::estimate(&rows).unwrap();
        let mut packed = PackedChunk::default();
        packed.pack(&rows, &estimate);
        let packed_row = packed.row(0);
        for cols in 1..=20 {
            let mut packed_slices = Vec::new();
            let mut dense_slices = Vec::new();
            packed_row.for_each_slice(cols, RowWrap::None, |s| packed_slices.push(s));
            reflow::for_each_slice_dense(&cells, cols, RowWrap::None, |s| dense_slices.push(s));
            assert_eq!(packed_slices, dense_slices, "cols={cols}");
            assert_eq!(packed_row.count_visual_rows(cols), dense_slices.len());
            for (idx, expected) in dense_slices.iter().enumerate() {
                assert_eq!(packed_row.slice_at(cols, idx, RowWrap::None), *expected);
                for off in expected.start..expected.end {
                    assert_eq!(packed_row.sub_row_for_offset(cols, off), idx);
                }
            }
        }
    }

    #[test]
    fn narrow_text_offsets_fall_back_at_the_exact_u16_boundary() {
        let limit = usize::from(u16::MAX);
        for bytes in [limit - 1, limit, limit + 1, limit + 2, limit * 2] {
            let rows = VecDeque::from([
                Row::new(vec![
                    Cell {
                        ch: 'é',
                        extra: Some("x".repeat(bytes - 7)),
                        ..Cell::default()
                    },
                    Cell {
                        ch: 'z',
                        ..Cell::default()
                    },
                ]),
                Row::new(vec![
                    Cell {
                        ch: 'a',
                        ..Cell::default()
                    },
                    Cell {
                        ch: '中',
                        ..Cell::default()
                    },
                ]),
            ]);
            let estimate = PackedChunk::estimate(&rows).unwrap();
            assert_eq!(estimate.text, bytes);
            assert_eq!(estimate.narrow, bytes <= limit);
            let mut packed = PackedChunk::default();
            packed.pack(&rows, &estimate);
            assert_eq!(
                matches!(packed.special, Specials::Narrow(_)),
                bytes <= limit
            );
            assert_eq!(packed.bytes(), estimate.bytes());
            assert_round_trip(&packed, &rows);
        }
    }

    #[test]
    fn narrow_columns_and_width_flags_never_truncate_exceptional_values() {
        let limit = usize::from(NARROW_COL_MASK);
        // Production batches are source-byte bounded before reaching these
        // widths. Direct packer callers still get checked, lossless fallback.
        for col in [limit - 1, limit, limit + 1] {
            let mut cells = vec![Cell::default(); col + 1];
            cells[col].ch = 'é';
            let rows = VecDeque::from([Row::new(cells)]);
            let estimate = PackedChunk::estimate(&rows).unwrap();
            assert_eq!(estimate.narrow, col <= limit);
            let mut packed = PackedChunk::default();
            packed.pack(&rows, &estimate);
            assert_eq!(packed.bytes(), estimate.bytes());
            assert_round_trip(&packed, &rows);
        }
        for width in [0, 1, 2, 3, 4, u8::MAX] {
            let rows = VecDeque::from([Row::new(vec![Cell {
                ch: 'é',
                width,
                extra: Some(String::new()),
                ..Cell::default()
            }])]);
            let estimate = PackedChunk::estimate(&rows).unwrap();
            assert_eq!(estimate.narrow, width <= 3);
            let mut packed = PackedChunk::default();
            packed.pack(&rows, &estimate);
            assert_round_trip(&packed, &rows);
        }
    }

    #[test]
    fn format_changes_release_the_old_record_buffer_and_keep_capacity_accounted() {
        let mut packed = PackedChunk::default();
        for width in [1, 4, 0, u8::MAX, 2, 3] {
            let rows = VecDeque::from([Row::new(vec![Cell {
                ch: 'é',
                width,
                extra: Some(String::new()),
                ..Cell::default()
            }])]);
            let estimate = PackedChunk::estimate(&rows).unwrap();
            let before = packed.bytes();
            let counts = crate::perf_bench::allocation_stats(|| packed.pack(&rows, &estimate));
            assert_eq!(counts.live_delta, packed.bytes() as i64 - before as i64);
            assert_eq!(packed.bytes(), estimate.bytes());
            assert_eq!(matches!(packed.special, Specials::Narrow(_)), width <= 3);
            assert_round_trip(&packed, &rows);
            let bytes = packed.bytes();
            packed.clear();
            assert_eq!(packed.bytes(), bytes, "clear retains accounted capacity");
        }
        let bytes = packed.bytes();
        let freed = crate::perf_bench::allocation_stats(|| drop(packed));
        assert_eq!(freed.live_delta, -(bytes as i64));
    }

    #[test]
    fn preflight_styles_cover_the_exact_fast_path_boundary_and_styled_blank_suffixes() {
        for runs in [
            1,
            2,
            PREFLIGHT_STYLES - 1,
            PREFLIGHT_STYLES,
            PREFLIGHT_STYLES + 1,
        ] {
            let rows: VecDeque<_> = (0..2)
                .map(|row| {
                    Row::new(
                        (0..128)
                            .map(|col| Cell {
                                ch: if col < 8 { 'x' } else { ' ' },
                                bg: Color::Rgb(Rgb::new(
                                    ((row * 128 + col).min(runs - 1) % 2) as u8,
                                    7,
                                    9,
                                )),
                                ..Cell::default()
                            })
                            .collect(),
                    )
                })
                .collect();
            let estimate = PackedChunk::estimate(&rows).unwrap();
            let mut packed = PackedChunk::default();
            packed.pack(&rows, &estimate);
            assert_eq!(packed.bytes(), estimate.bytes());
            for (i, row) in rows.iter().enumerate() {
                for (col, cell) in row.iter().enumerate() {
                    assert_eq!(packed.row(i).get(col), CellRef::from(cell), "runs={runs}");
                }
            }
        }
    }

    #[test]
    fn ascii_and_blank_tails_share_chunk_storage_and_styles() {
        let rows: VecDeque<_> = (0..32)
            .map(|_| {
                let mut cells = vec![Cell::default(); 200];
                for (c, ch) in cells.iter_mut().zip("hello".chars()) {
                    c.ch = ch;
                }
                Row::new(cells)
            })
            .collect();
        let estimate = PackedChunk::estimate(&rows).unwrap();
        let mut packed = PackedChunk::default();
        packed.pack(&rows, &estimate);
        assert_eq!(packed.text.len(), 32 * 5);
        assert_eq!(packed.special.len(), 0);
        assert_eq!(
            packed.styles.len(),
            1,
            "styles coalesce across row boundaries"
        );
        assert!(packed.bytes() < 32 * 200 * size_of::<Cell>() / 100);
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(packed.row(i).identity(), (row.id, row.revision));
            for (col, cell) in row.iter().enumerate() {
                assert_eq!(packed.row(i).get(col), CellRef::from(cell));
            }
        }
    }

    #[test]
    fn all_empty_batch_packs_with_zero_style_runs() {
        let rows: VecDeque<_> = (0..32).map(|_| Row::new(Vec::new())).collect();
        let estimate = PackedChunk::estimate(&rows).unwrap();
        assert_eq!(estimate.styles, 0);
        let mut packed = PackedChunk::default();
        packed.pack(&rows, &estimate);
        assert_eq!(packed.bytes(), estimate.bytes());
        assert_eq!(packed.len(), 32);
        for i in 0..32 {
            assert_eq!(packed.row(i).len(), 0);
            assert_eq!(packed.row(i).count_visual_rows(80), 1);
            assert_eq!(packed.row(i).ascii_text(), Some(""));
        }
    }

    #[test]
    fn arbitrary_clusters_continuations_and_all_attributes_round_trip() {
        let chars = ['a', ' ', '中', 'é', '👨', '\0', 'İ'];
        let extras = [
            None,
            Some(""),
            Some("\u{301}"),
            Some("\u{200d}👩\u{200d}👧"),
            Some("x y"),
        ];
        let underlines = [
            UnderlineStyle::None,
            UnderlineStyle::Single,
            UnderlineStyle::Double,
            UnderlineStyle::Curly,
            UnderlineStyle::Dotted,
            UnderlineStyle::Dashed,
        ];
        let mut seed = 7_u64;
        let mut rows = VecDeque::new();
        for _ in 0..32 {
            let cells = (0..79)
                .map(|_| {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    let n = (seed >> 32) as usize;
                    let fg = match (n >> 24) % 3 {
                        0 => Color::Default,
                        1 => Color::Indexed((n >> 8) as u8),
                        _ => Color::Rgb(Rgb::new(17, (n >> 8) as u8, 199)),
                    };
                    let bg = match (n >> 26) % 3 {
                        0 => Color::Default,
                        1 => Color::Indexed((n >> 16) as u8),
                        _ => Color::Rgb(Rgb::new((n >> 16) as u8, 83, 5)),
                    };
                    let underline_color = match (n >> 6) & 3 {
                        0 => None,
                        1 => Some(Color::Indexed((n >> 8) as u8)),
                        _ => Some(Color::Rgb(Rgb::new(1, 2, 3))),
                    };
                    Cell {
                        ch: chars[n % chars.len()],
                        extra: extras[(n / 7) % extras.len()].map(Into::into),
                        width: ((n / 35) % 3) as u8,
                        fg,
                        bg,
                        bold: n & 1 != 0,
                        dim: n & 2 != 0,
                        italic: n & 4 != 0,
                        inverse: n & 8 != 0,
                        strikethrough: n & 16 != 0,
                        overline: n & 32 != 0,
                        underline: underlines[(n / 105) % underlines.len()],
                        underline_color,
                        hyperlink: (n & 128 != 0).then_some(n as u16),
                    }
                })
                .collect();
            rows.push_back(Row::new(cells));
        }
        for narrow in [true, false] {
            let mut estimate = PackedChunk::estimate(&rows).unwrap();
            assert!(estimate.narrow);
            estimate.narrow = narrow;
            let mut packed = PackedChunk::default();
            packed.pack(&rows, &estimate);
            assert_round_trip(&packed, &rows);
            assert_eq!(packed.bytes(), estimate.bytes());
        }
    }
}
