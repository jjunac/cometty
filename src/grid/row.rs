//! Logical row identity is independent of screen position and buffer storage.
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};

use super::Cell;

static NEXT_ROW: AtomicU64 = AtomicU64::new(1);

/// How a row terminates relative to the following row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowWrap {
    /// Hard line break (explicit newline, erase, resize, or bottom of buffer).
    #[default]
    None,
    /// Auto-wrapped (DECAWM) after filling the last column.
    Soft,
    /// Auto-wrapped because a double-width character did not fit in the last
    /// column; the final column holds synthetic padding rather than text.
    WidePad,
}

impl RowWrap {
    pub fn is_wrapped(self) -> bool {
        self != Self::None
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Row {
    pub id: u64,
    pub revision: u64,
    pub wrap: RowWrap,
    cells: Vec<Cell>,
}

impl Clone for Row {
    fn clone(&self) -> Self {
        // A copied row is new storage: it must never masquerade as the row
        // whose identity caches (search/snapshot) captured.
        Self {
            id: NEXT_ROW.fetch_add(1, Ordering::Relaxed),
            revision: 0,
            wrap: self.wrap,
            cells: self.cells.clone(),
        }
    }
}

impl Row {
    pub fn new(cells: Vec<Cell>) -> Self {
        Self {
            id: NEXT_ROW.fetch_add(1, Ordering::Relaxed),
            revision: 0,
            wrap: RowWrap::None,
            cells,
        }
    }

    pub(crate) fn from_parts(id: u64, revision: u64, wrap: RowWrap, cells: Vec<Cell>) -> Self {
        Self {
            id,
            revision,
            wrap,
            cells,
        }
    }

    pub(crate) fn into_parts(self) -> (u64, u64, RowWrap, Vec<Cell>) {
        (self.id, self.revision, self.wrap, self.cells)
    }

    /// Trim cells in place without bumping `revision` (used when stripping
    /// trailing default blanks on archive; visible content is unchanged).
    pub(crate) fn truncate_raw(&mut self, len: usize) {
        self.cells.truncate(len);
    }

    /// Move `other`'s cells onto the end of `self` without cloning cluster
    /// tails; leaves `other` empty so its cell buffer can be recycled.
    pub(crate) fn append_cells_from(&mut self, other: &mut Row) {
        self.cells.append(&mut other.cells);
        self.revision = self.revision.wrapping_add(1);
    }

    /// Length up to and including the last non-default-blank cell (`0` when
    /// every cell is a default blank).
    pub(crate) fn trimmed_len(&self) -> usize {
        self.cells
            .iter()
            .rposition(|c| !c.is_default_blank())
            .map_or(0, |col| col + 1)
    }

    /// True when any cell has a non-unit display width (`width != 1`).
    pub(crate) fn has_wide(&self) -> bool {
        self.cells.iter().any(|c| c.width != 1)
    }

    pub fn set_wrap(&mut self, wrap: RowWrap) {
        if self.wrap != wrap {
            self.wrap = wrap;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn recycle(&mut self, cols: usize, fill: &Cell) {
        self.id = NEXT_ROW.fetch_add(1, Ordering::Relaxed);
        self.revision = 0;
        self.wrap = RowWrap::None;
        self.cells.clear();
        // A formerly very wide row must not become a permanently oversized
        // spare. There is no free list: only one directly recycled row.
        if self.cells.capacity() > cols.saturating_mul(2) {
            self.cells = Vec::new();
        }
        self.cells.resize(cols, fill.clone());
    }

    pub fn bytes(&self) -> usize {
        self.cells.capacity() * size_of::<Cell>()
            + self
                .cells
                .iter()
                .map(|c| c.extra.as_ref().map_or(0, String::capacity))
                .sum::<usize>()
    }
}

impl Deref for Row {
    type Target = Vec<Cell>;
    fn deref(&self) -> &Self::Target {
        &self.cells
    }
}

impl DerefMut for Row {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.revision = self.revision.wrapping_add(1);
        &mut self.cells
    }
}

impl AsRef<[Cell]> for Row {
    fn as_ref(&self) -> &[Cell] {
        &self.cells
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_tail_capacity_not_just_length_is_charged_and_released() {
        let mut tail = String::with_capacity(8192);
        tail.push('\u{301}');
        let mut row = Row::new(vec![Cell {
            extra: Some(tail),
            ..Cell::default()
        }]);
        assert_eq!(row.bytes(), row.capacity() * size_of::<Cell>() + 8192);
        row.recycle(1, &Cell::default());
        assert_eq!(row.bytes(), row.capacity() * size_of::<Cell>());
    }
}
