//! History stores unwrapped logical lines in immutable compact chunks and
//! projects visual rows lazily for the current grid width. Resizing updates
//! per-chunk visual counts without rewriting sealed payloads, so shrinking
//! never truncates text or evicts scrollback lines and widening unwraps them
//! losslessly.

use super::reflow::VisualSlice;
use super::{Cell, CellRef, Grid, Row, RowWrap};
use std::borrow::Cow;

mod packed;
mod storage;

pub(super) use storage::History;
use storage::StoredRow;

/// A borrowed visual-row view shared by rendering, search, selection, dump,
/// and links. Structural right padding and `WidePad` margin cells resolve to
/// `CellRef::DEFAULT_BLANK` (following the active theme without rewriting
/// sealed history).
#[derive(Clone, Copy, Debug)]
pub struct RowView<'a> {
    row: StoredRow<'a>,
    slice_start: usize,
    slice_end: usize,
    cols: usize,
    sub_row: usize,
    wrap: RowWrap,
}

impl<'a> RowView<'a> {
    pub fn identity(&self) -> (u64, u64, u64) {
        let (id, revision) = self.row.identity();
        (
            id,
            revision,
            ((self.cols as u64) << 32) | (self.sub_row as u64),
        )
    }

    pub fn wrap(&self) -> RowWrap {
        self.wrap
    }

    pub fn len(&self) -> usize {
        self.cols
    }

    pub fn get(&self, col: usize) -> Option<CellRef<'a>> {
        self.get_with_cursor(col, None)
    }

    fn get_with_cursor(
        &self,
        col: usize,
        cursor: Option<&mut packed::Cursor>,
    ) -> Option<CellRef<'a>> {
        if col >= self.cols {
            return None;
        }
        let slice_len = self.slice_end - self.slice_start;
        if self.cols == 1 && slice_len == 2 {
            // A wide character projected onto a 1-column viewport degrades
            // visually to width 1 while its stored logical pair stays intact.
            let mut cell = self.get_logical(self.slice_start, cursor);
            cell.width = 1;
            return Some(cell);
        }
        if col >= slice_len {
            return Some(CellRef::DEFAULT_BLANK);
        }
        Some(self.get_logical(self.slice_start + col, cursor))
    }

    #[inline]
    fn get_logical(&self, logical_col: usize, cursor: Option<&mut packed::Cursor>) -> CellRef<'a> {
        match self.row {
            StoredRow::Dense(row) => (&row[logical_col]).into(),
            StoredRow::Packed(row) => match cursor {
                Some(cursor) => row.get_next(logical_col, cursor),
                None => row.get(logical_col),
            },
        }
    }

    pub fn iter(&self) -> RowIter<'a> {
        RowIter {
            view: *self,
            front: 0,
            back: self.cols,
            cursor: match self.row {
                StoredRow::Dense(_) => packed::Cursor::default(),
                StoredRow::Packed(row) => {
                    if self.slice_start < self.slice_end {
                        row.cursor_at(self.slice_start)
                    } else {
                        packed::Cursor::default()
                    }
                }
            },
        }
    }

    pub fn to_vec(self) -> Vec<Cell> {
        self.iter().map(CellRef::to_cell).collect()
    }

    /// Decode directly into the already bounded shared viewport snapshot.
    pub fn copy_into(self, dst: &mut Vec<Cell>) {
        dst.truncate(self.cols);
        let existing = dst.len();
        if let Some(cells) = self.as_slice() {
            // Preserve the original dense live-screen copy path. Only compact
            // or width-projected rows need borrowed-cell decoding.
            for (dst, src) in dst.iter_mut().zip(cells) {
                dst.clone_from(src);
            }
            dst.extend_from_slice(&cells[existing..]);
            return;
        }
        let mut cells = self.iter();
        for cell in dst.iter_mut() {
            cells.next().expect("snapshot column").copy_into(cell);
        }
        dst.reserve(self.cols - existing);
        dst.extend(cells.map(CellRef::to_cell));
    }

    pub fn as_slice(&self) -> Option<&'a [Cell]> {
        match self.row {
            StoredRow::Dense(row)
                if self.slice_start == 0
                    && self.slice_end == self.cols
                    && self.cols == row.len() =>
            {
                Some(row)
            }
            _ => None,
        }
    }

    /// A compact ASCII row is already a search haystack with byte == column.
    /// Slice directly to this visual sub-row without copying or decoding cells.
    pub fn ascii_text(&self) -> Option<&'a str> {
        let StoredRow::Packed(row) = self.row else {
            return None;
        };
        let text = row.ascii_text()?;
        let start = self.slice_start.min(text.len());
        let end = self.slice_end.min(text.len());
        Some(text[start..end].trim_end_matches(' '))
    }

    pub fn materialize(self) -> Cow<'a, [Cell]> {
        self.as_slice()
            .map_or_else(|| Cow::Owned(self.to_vec()), Cow::Borrowed)
    }
}

pub struct RowIter<'a> {
    view: RowView<'a>,
    front: usize,
    back: usize,
    cursor: packed::Cursor,
}

impl<'a> Iterator for RowIter<'a> {
    type Item = CellRef<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        let cell = self
            .view
            .get_with_cursor(self.front, Some(&mut self.cursor));
        self.front += 1;
        cell
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.back - self.front;
        (remaining, Some(remaining))
    }
}

impl DoubleEndedIterator for RowIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        self.view.get(self.back)
    }
}

impl ExactSizeIterator for RowIter<'_> {}

impl PartialEq for RowView<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

impl Grid {
    pub(super) fn live_row_view(row: &Row) -> RowView<'_> {
        RowView {
            row: StoredRow::Dense(row),
            slice_start: 0,
            slice_end: row.len(),
            cols: row.len(),
            sub_row: 0,
            wrap: row.wrap,
        }
    }

    #[inline]
    fn projected_row_view<'a>(row: StoredRow<'a>, slice: VisualSlice, cols: usize) -> RowView<'a> {
        RowView {
            row,
            slice_start: slice.start,
            slice_end: slice.end,
            cols,
            sub_row: slice.sub_row,
            wrap: slice.wrap,
        }
    }

    pub(super) fn history_row_view(&self, visual_idx: usize) -> Option<RowView<'_>> {
        let (row, slice) = self.scrollback.get_visual(visual_idx)?;
        Some(Self::projected_row_view(row, slice, self.cols))
    }

    pub(super) fn for_each_history_row<'a>(
        &'a self,
        start: usize,
        end: usize,
        mut f: impl FnMut(usize, RowView<'a>),
    ) {
        let cols = self.cols;
        self.scrollback
            .for_each_visual_row(start, end, |idx, row, slice| {
                f(idx, Self::projected_row_view(row, slice, cols));
            });
    }

    pub(super) fn pop_history(&mut self) -> Option<Row> {
        let (evicted_visuals, row) = self.scrollback.pop_front()?;
        self.history_dropped = self.history_dropped.saturating_add(evicted_visuals as u64);
        row
    }

    pub fn history_bytes(&self) -> usize {
        self.scrollback.bytes()
    }

    pub fn history_dropped(&self) -> u64 {
        self.history_dropped
    }

    pub(super) fn enforce_history_budget(&mut self) {
        Self::enforce_history_limits(
            &mut self.scrollback,
            self.max_scrollback,
            self.max_history_bytes,
            &mut self.history_dropped,
        );
        self.scroll_offset = self.scroll_offset.min(self.scrollback.visual_len());
    }

    /// Move a live row into history and directly recycle an evicted or merged
    /// buffer. A zero line/byte cap retains no history at all.
    pub(super) fn archive_row(&mut self, row: Row) -> Row {
        let fill = self.erase_cell();
        let mut spare = None;
        if self.max_scrollback == 0 || self.max_history_bytes == 0 {
            // The row leaves the global line sequence even though it was
            // never retained: surviving lines still rebase by one.
            self.history_dropped = self.history_dropped.saturating_add(1);
            spare = Some(row);
        } else {
            // Pre-evict before pushing a new logical line so a freshly emptied
            // packed chunk is immediately reusable on the very next seal.
            if self.scrollback.open_wrap() == RowWrap::None
                && self.scrollback.logical_len() >= self.max_scrollback
            {
                spare = self.pop_history();
            }
            if let Some(recycled) = self.scrollback.push_live_row(row)
                && spare.is_none()
            {
                spare = Some(recycled);
            }
            if spare.is_none() {
                spare = self.scrollback.take_spare();
            }
            while self.scrollback.logical_len() > self.max_scrollback {
                let evicted = self.pop_history();
                if spare.is_none() {
                    spare = evicted;
                }
            }
            if self.history_bytes() > self.max_history_bytes {
                self.scrollback.seal();
                if spare.is_none() {
                    spare = self.scrollback.take_spare();
                }
                self.scrollback.release_unused();
            }
            while !self.scrollback.is_empty() && self.history_bytes() > self.max_history_bytes {
                let evicted = self.pop_history();
                if spare.is_none() {
                    spare = evicted;
                }
                if self.history_bytes() > self.max_history_bytes {
                    self.scrollback.release_unused();
                }
            }
            if self.scrollback.is_empty() || self.history_bytes() > self.max_history_bytes {
                self.scrollback.release_unused();
            }
        }
        let mut next = spare.unwrap_or_else(|| Row::new(Vec::new()));
        next.recycle(self.cols, &fill);
        next
    }

    pub(super) fn reset_history(&mut self) {
        self.history_dropped = self
            .history_dropped
            .saturating_add(self.scrollback.visual_len() as u64);
        self.scrollback = History::new(self.cols);
        self.scroll_offset = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Config, theme::Theme};

    /// Reference eager non-destructive wrap of one logical line at `width`.
    fn reference_wrap_line(line: &[Cell], width: usize, blank: &Cell) -> Vec<(Vec<Cell>, RowWrap)> {
        let mut out = Vec::new();
        super::super::reflow::for_each_slice_dense(line, width, RowWrap::None, |slice| {
            let row = super::super::reflow::materialize_slice(line, slice, width, blank, None);
            out.push((row.to_vec(), slice.wrap));
        });
        out
    }

    #[test]
    fn lazy_reflow_matches_eager_reference_without_rewriting_sealed_chunks() {
        let mut g = Grid::new(9, 2, Theme::default());
        let mut reference: Vec<Vec<Cell>> = Vec::new();
        for (i, width) in [12, 7, 11, 4, 8, 3, 9, 2, 6, 13]
            .into_iter()
            .cycle()
            .take(100)
            .enumerate()
        {
            // Write one hard-broken line on row 0 and archive it into scrollback.
            g.set_cursor(0, 0);
            g.erase_in_line(2);
            g.put_char('e');
            g.put_char('\u{301}');
            if g.cols() >= 3 {
                g.put_char('中');
            }
            while g.cursor().x < g.cols() {
                g.put_char('x');
            }
            let trimmed = g.cells[0].trimmed_len();
            reference.push(g.cells[0][..trimmed].to_vec());
            g.scroll_up(1);
            g.scrollback.seal();
            let ptrs = g.scrollback.storage_addresses();
            if i % 3 == 0 {
                g.set_theme(Theme::vscode());
            }
            if i % 3 == 1 {
                g.set_theme(Theme::default());
            }
            let blank = g.blank_cell();
            // Resize width only (keep live screen empty below so scrollback is
            // not pulled back onto live during this pure history test).
            g.set_cursor(0, 0);
            g.erase_in_display(2);
            g.resize(width, 2);
            let expected_rows: Vec<(Vec<Cell>, RowWrap)> = reference
                .iter()
                .flat_map(|line| reference_wrap_line(line, width, &blank))
                .collect();
            assert_eq!(g.scrollback_len(), expected_rows.len(), "step {i}");
            for (line, (expected_cells, expected_wrap)) in expected_rows.iter().enumerate() {
                let view = g.global_line(line).unwrap();
                assert_eq!(view.to_vec(), *expected_cells, "step {i} line {line}");
                assert_eq!(view.wrap(), *expected_wrap, "step {i} line {line}");
            }
            assert_eq!(
                g.scrollback.storage_addresses(),
                ptrs,
                "sealed history never rewritten on resize"
            );
        }
    }

    #[test]
    fn row_recycling_preserves_moves_but_never_reuses_logical_identity() {
        let mut cfg = Config::default();
        cfg.terminal.scrollback_lines = 1;
        let mut g = Grid::new_with_config(10, 2, Theme::default(), &cfg);
        g.put_char('a');
        let id = g.cells[0].id;
        let ptr = g.cells[0].as_ptr();
        g.scroll_up(1);
        assert_eq!(g.global_line(0).unwrap().identity().0, id);
        g.sgr(&[44]);
        g.scroll_up(1);
        assert_eq!(g.cells[1].as_ptr(), ptr);
        assert_ne!(g.cells[1].id, id);
        assert!(
            g.cells[1]
                .iter()
                .all(|c| c.bg == g.pen.bg && c.extra.is_none())
        );
        assert!(g.history_bytes() <= cfg.terminal.scrollback_bytes);
    }

    #[test]
    fn history_budget_counts_extras_and_capacity_and_zero_caps_retain_nothing() {
        let mut cfg = Config::default();
        cfg.terminal.scrollback_bytes = 4096;
        let mut g = Grid::new_with_config(4, 2, Theme::default(), &cfg);
        for _ in 0..100 {
            g.set_cursor(0, 0);
            g.cells[0][0].extra = Some("x".repeat(2000));
            g.scroll_up(1);
            assert!(g.history_bytes() <= 4096);
        }
        assert!(g.history_dropped() > 0);
        cfg.terminal.scrollback_bytes = 0;
        g.apply_terminal_config(&cfg.terminal);
        let dropped = g.history_dropped();
        g.scroll_up(5);
        assert_eq!(g.scrollback_len(), 0);
        assert_eq!(g.history_bytes(), 0);
        assert_eq!(
            g.history_dropped(),
            dropped + 5,
            "discarded rows still shift global line identities"
        );
        cfg.terminal.scrollback_bytes = 4096;
        cfg.terminal.scrollback_lines = 0;
        g.apply_terminal_config(&cfg.terminal);
        g.scroll_up(5);
        assert_eq!(g.history_bytes(), 0);
    }

    #[test]
    fn narrowed_and_widened_history_preserves_search_links_and_copy() {
        let mut g = Grid::new(20, 2, Theme::default());
        for c in "prefix https://x.y".chars() {
            g.put_char(c);
        }
        g.scroll_up(1);
        g.resize(6, 2);
        // Narrowed into 3 soft-wrapped visual rows; multi-line link stays clickable!
        assert_eq!(g.scrollback_len(), 3);
        let ctx = crate::links::LinkContext::web_only(true);
        assert_eq!(
            crate::links::detected_link_at_in_grid_with_probe(&g, 0, 0, &ctx, |_| false),
            None
        );
        assert_eq!(
            crate::links::detected_link_at_in_grid_with_probe(&g, 1, 2, &ctx, |_| false),
            Some(crate::links::LinkTarget::Url("https://x.y".to_string()))
        );
        assert_eq!(
            crate::links::detected_link_at_in_grid_with_probe(&g, 2, 2, &ctx, |_| false),
            Some(crate::links::LinkTarget::Url("https://x.y".to_string()))
        );
        // Widening back unwraps cleanly to 1 visual row; search, links, copy all agree.
        g.resize(20, 2);
        assert_eq!(g.scrollback_len(), 1);
        assert_eq!(crate::search::find_matches(&g, "https").len(), 1);
        assert_eq!(
            crate::links::detect_urls(&g.global_line(0).unwrap().materialize()).len(),
            1
        );
        assert_eq!(
            g.global_line_cells(0)
                .unwrap()
                .iter()
                .map(|c| c.ch)
                .collect::<String>(),
            "prefix https://x.y  "
        );
    }

    #[test]
    fn chunk_boundaries_and_partial_eviction_keep_exact_line_caps_and_identities() {
        use std::collections::VecDeque;
        for cap in [1, 13, 32, 33, 65, 100] {
            let mut cfg = Config::default();
            cfg.terminal.scrollback_lines = cap;
            let mut grid = Grid::new_with_config(40, 2, Theme::default(), &cfg);
            let mut expected = VecDeque::new();
            for i in 0_usize..250 {
                grid.set_cursor(0, 0);
                for ch in format!("row {i:03}").chars() {
                    grid.put_char(ch);
                }
                expected.push_back((grid.cells[0].id, grid.cells[0].to_vec()));
                if expected.len() > cap {
                    expected.pop_front();
                }
                grid.scroll_up(1);
                assert_eq!(grid.scrollback_len(), expected.len());
                assert_eq!(grid.history_dropped(), (i + 1).saturating_sub(cap) as u64);
                for (line, (id, cells)) in expected.iter().enumerate() {
                    let view = grid.global_line(line).unwrap();
                    assert_eq!(view.identity().0, *id, "cap {cap}, output {i}, line {line}");
                    assert_eq!(view.to_vec(), *cells);
                }
                assert!(grid.history_bytes() <= cfg.terminal.scrollback_bytes);
            }
        }
    }

    #[test]
    fn complete_chunks_keep_reflow_unicode_links_and_snapshot_equivalent() {
        let mut grid = Grid::new(80, 2, Theme::default());
        let mut reference: Vec<Vec<Cell>> = Vec::new();
        for index in 0..96 {
            grid.set_cursor(0, 0);
            grid.set_hyperlink(Some("https://example.com"));
            for ch in "e\u{301} 👨\u{200d}👩\u{200d}👧 中 https://example.com".chars() {
                grid.put_char(ch);
            }
            if index == 0 {
                // The first sealed chunk needs wide text offsets; later chunks
                // use narrow records. Projection/copy must treat both alike.
                grid.cells[0][0]
                    .extra
                    .as_mut()
                    .unwrap()
                    .push_str(&"x".repeat(usize::from(u16::MAX)));
            }
            grid.set_hyperlink(None);
            grid.sgr(&[44]);
            grid.erase_in_line(0);
            let trimmed = grid.cells[0].trimmed_len();
            reference.push(grid.cells[0][..trimmed].to_vec());
            grid.scroll_up(1);
        }
        // Clear live screen so height/width resizes keep all 96 lines in history.
        grid.sgr(&[0]);
        grid.set_cursor(0, 0);
        grid.erase_in_display(2);
        let original = grid.scrollback.storage_addresses();
        for (n, width) in [81, 18, 60, 3, 80, 1, 90].into_iter().enumerate() {
            grid.set_theme(if n % 2 == 0 {
                Theme::vscode()
            } else {
                Theme::default()
            });
            let blank = grid.blank_cell();
            grid.resize(width, 2);
            assert_eq!(grid.scrollback.storage_addresses(), original);
            let expected: Vec<(Vec<Cell>, RowWrap)> = reference
                .iter()
                .flat_map(|line| reference_wrap_line(line, width, &blank))
                .collect();
            assert_eq!(grid.scrollback_len(), expected.len(), "width={width}");
            for (line, (expected_cells, expected_wrap)) in expected.iter().enumerate() {
                let row = grid.global_line(line).unwrap();
                assert_eq!(row.wrap(), *expected_wrap, "width={width} line={line}");
                assert_eq!(row.to_vec(), *expected_cells, "width={width} line={line}");
                assert_eq!(
                    row.iter().rev().map(CellRef::to_cell).collect::<Vec<_>>(),
                    expected_cells.iter().rev().cloned().collect::<Vec<_>>()
                );
                let mut mixed = row.iter();
                if width > 1 {
                    assert_eq!(mixed.next().unwrap().to_cell(), expected_cells[0]);
                    assert_eq!(
                        mixed.next_back().unwrap().to_cell(),
                        expected_cells[width - 1]
                    );
                    assert_eq!(
                        mixed.map(CellRef::to_cell).collect::<Vec<_>>(),
                        expected_cells[1..width - 1]
                    );
                }
                let mut snapshot = vec![Cell::default(); width + 10];
                row.copy_into(&mut snapshot);
                assert_eq!(snapshot, *expected_cells);
            }
        }
        // After widening back to 90 (even after passing through width 1!),
        // all 96 lines and their URLs & wide clusters survived completely intact.
        assert_eq!(crate::search::find_matches(&grid, "https").len(), 96);
        assert_eq!(
            crate::links::detect_urls(&grid.global_line(0).unwrap().materialize()).len(),
            1
        );
        grid.clear_scrollback();
        assert_eq!(grid.history_bytes(), 0);
        assert_eq!(grid.history_dropped(), 96);
    }

    #[test]
    fn tiny_budgets_lowered_caps_and_zero_release_chunks_and_packing_buffers() {
        for budget in [1, 1024, 4096, 16 * 1024, 64 * 1024] {
            let mut cfg = Config::default();
            cfg.terminal.scrollback_bytes = budget;
            let mut grid = Grid::new_with_config(200, 2, Theme::default(), &cfg);
            for i in 0..300 {
                grid.set_cursor(0, 0);
                grid.put_char(if i % 2 == 0 { 'a' } else { 'b' });
                grid.scroll_up(1);
                assert!(
                    grid.history_bytes() <= budget,
                    "budget {budget}, output {i}"
                );
                assert_eq!(
                    grid.history_dropped() as usize + grid.scrollback_len(),
                    i + 1
                );
            }
            cfg.terminal.scrollback_bytes = 512;
            grid.apply_terminal_config(&cfg.terminal);
            assert!(grid.history_bytes() <= 512);
            cfg.terminal.scrollback_lines = 0;
            grid.apply_terminal_config(&cfg.terminal);
            assert_eq!(grid.history_bytes(), 0);
            assert_eq!(grid.history_dropped(), 300);
        }
    }

    #[test]
    fn searching_compact_cluster_text_does_not_allocate_owned_cell_tails() {
        let mut grid = Grid::new(80, 2, Theme::default());
        for _ in 0..96 {
            grid.set_cursor(0, 0);
            for ch in "e\u{301}".repeat(60).chars() {
                grid.put_char(ch);
            }
            grid.scroll_up(1);
        }
        let before = grid.history_bytes();
        let counts = crate::perf_bench::allocation_stats(|| {
            assert!(crate::search::find_matches(&grid, "missing").is_empty());
        });
        assert!(counts.largest_request < 8192);
        // One haystack/span workspace, not 5,760 separately allocated tails.
        assert!(
            crate::perf_bench::allocation_counts(|| {
                assert!(crate::search::find_matches(&grid, "missing").is_empty());
            })
            .0 < 10
        );
        assert_eq!(
            grid.history_bytes(),
            before,
            "search never retains expanded history"
        );
    }

    #[test]
    fn compact_ascii_search_matches_dense_search_across_reflow() {
        let mut grid = Grid::new(60, 2, Theme::default());
        for _ in 0..20 {
            grid.set_cursor(0, 0);
            for ch in "Aa aa  Aaa https://example.com".chars() {
                grid.put_char(ch);
            }
            grid.scroll_up(1);
        }
        let queries = [
            "a",
            "Aa",
            "aa",
            " ",
            "  ",
            "https",
            "https://example.com",
            "missing",
            "é",
        ];
        let expected: Vec<_> = queries
            .iter()
            .map(|q| crate::search::find_matches(&grid, q))
            .collect();
        let identities: Vec<_> = (0..20)
            .map(|i| grid.global_line(i).unwrap().identity())
            .collect();
        grid.scrollback.seal();
        assert!(grid.global_line(0).unwrap().ascii_text().is_some());
        for (query, expected) in queries.iter().zip(&expected) {
            assert_eq!(
                crate::search::find_matches(&grid, query),
                *expected,
                "query {query:?}"
            );
        }
        for (i, identity) in identities.iter().enumerate() {
            assert_eq!(grid.global_line(i).unwrap().identity(), *identity);
        }
        grid.scroll_to_top();
        assert!(!crate::links::HintView::build(&grid, true).rows[0].is_empty());
        // Shrink to 5 cols: ascii_text slices each wrapped sub-row cleanly.
        grid.resize(5, 2);
        assert_eq!(grid.global_line(0).unwrap().ascii_text(), Some("Aa aa"));
        assert_eq!(grid.global_line(1).unwrap().ascii_text(), Some("  Aaa"));
        assert_eq!(grid.global_line(2).unwrap().ascii_text(), Some(" http"));
        // Widen back to 60: every match and link returns identically.
        grid.resize(60, 2);
        for (query, expected) in queries.iter().zip(&expected) {
            assert_eq!(
                crate::search::find_matches(&grid, query),
                *expected,
                "after round-trip query {query:?}"
            );
        }
        grid.scroll_to_top();
        assert!(!crate::links::HintView::build(&grid, true).rows[0].is_empty());
        assert_eq!(
            grid.global_line(0).unwrap().ascii_text(),
            Some("Aa aa  Aaa https://example.com")
        );
    }

    #[test]
    fn saturated_compact_history_reuses_buffers_without_per_line_allocations() {
        let mut terminal = crate::term::Terminal::new(200, 2, Theme::default());
        for _ in 0..20_000 {
            terminal.feed(b"x\r\n");
        }
        assert_eq!(terminal.grid().scrollback_len(), 10_000);
        assert!(terminal.grid().history_bytes() < 10_000 * 200 * size_of::<Cell>() / 10);
        assert_eq!(
            crate::perf_bench::allocation_counts(|| {
                for _ in 0..2000 {
                    terminal.feed(b"x\r\n");
                }
            }),
            (0, 0, 0)
        );
    }

    #[test]
    fn mixed_resize_eviction_clear_and_budget_changes_match_dense_reference() {
        use std::collections::VecDeque;
        let mut config = Config::default();
        config.terminal.scrollback_lines = 128;
        let mut grid = Grid::new_with_config(80, 2, Theme::default(), &config);
        // Reference tracks logical lines `(id, trimmed_cells)` in scrollback.
        let mut expected: VecDeque<(u64, Vec<Cell>)> = VecDeque::new();
        let mut dropped = 0u64;
        let mut seed = 19_u64;
        for step in 0..1000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let n = (seed >> 32) as usize;
            let width_before = grid.cols();
            match if step % 100 < 80 { 0 } else { n % 4 } {
                0 => {
                    grid.set_cursor(0, 0);
                    grid.sgr(&[if n & 1 == 0 { 44 } else { 0 }]);
                    grid.erase_in_line(2);
                    grid.set_hyperlink((n & 2 == 0).then_some("https://example.com"));
                    for ch in ["a", "e\u{301}", "中é", "👨\u{200d}👩"][n % 4].chars() {
                        grid.put_char(ch);
                    }
                    let trimmed = grid.cells[0].trimmed_len();
                    expected.push_back((grid.cells[0].id, grid.cells[0][..trimmed].to_vec()));
                    grid.scroll_up(1);
                    // Keep live screen clean so resize steps test pure history reflow.
                    grid.sgr(&[0]);
                    grid.set_cursor(0, 0);
                    grid.erase_in_display(2);
                }
                1 => {
                    grid.set_theme(if n & 4 == 0 {
                        Theme::vscode()
                    } else {
                        Theme::default()
                    });
                    let width = [8, 16, 40, 80][n % 4];
                    grid.resize(width, 2);
                }
                2 => {
                    config.terminal.scrollback_lines = [0, 1, 17, 33, 64, 128][n % 6];
                    config.terminal.scrollback_bytes = [0, 512, 4096, 65536, 1024 * 1024][n % 5];
                    grid.apply_terminal_config(&config.terminal);
                }
                _ => grid.clear_scrollback(),
            }
            let delta = (grid.history_dropped() - dropped) as usize;
            let mut rem = delta;
            while rem > 0 {
                let (_, evicted_line) = expected.pop_front().expect("evicted line");
                let vlen =
                    super::super::reflow::count_visual_rows_dense(&evicted_line, width_before);
                assert!(
                    rem >= vlen,
                    "step {step}: partial visual eviction {rem} < {vlen}"
                );
                rem -= vlen;
            }
            dropped = grid.history_dropped();
            assert!(grid.history_bytes() <= config.terminal.scrollback_bytes);

            let blank = grid.blank_cell();
            let width = grid.cols();
            let mut visual = 0usize;
            for (id, line) in &expected {
                for (expected_cells, expected_wrap) in reference_wrap_line(line, width, &blank) {
                    let row = grid.global_line(visual).unwrap();
                    assert_eq!(row.identity().0, *id, "step {step}, line {visual}");
                    assert_eq!(row.wrap(), expected_wrap, "step {step}, line {visual}");
                    assert_eq!(row.to_vec(), expected_cells, "step {step}, line {visual}");
                    visual += 1;
                }
            }
            assert_eq!(grid.scrollback_len(), visual, "step {step}");
        }
    }

    #[test]
    fn theme_switch_rethemes_sealed_and_projected_history_without_rewriting() {
        use crate::theme::Rgb;

        let mut grid = Grid::new(10, 2, Theme::tokyo_night());
        for _ in 0..40 {
            grid.set_cursor(0, 0);
            grid.sgr(&[0]);
            grid.put_char('d');
            grid.sgr(&[31]);
            grid.put_char('r');
            grid.sgr(&[38, 2, 10, 20, 30]);
            grid.put_char('t');
            grid.sgr(&[0]);
            grid.put_char('中');
            grid.scroll_up(1);
        }
        grid.set_cursor(0, 0);
        grid.erase_in_display(2);
        grid.scrollback.seal();
        // Shrink across the wide char (`drt中` -> `drt ` WidePad + `中  ` None),
        // then switch theme while wrapped AND after widening back to 10.
        grid.resize(4, 2);
        let before_ptrs = grid.scrollback.storage_addresses();

        let next = Theme::vscode();
        grid.set_theme(next);
        assert_eq!(
            grid.scrollback.storage_addresses(),
            before_ptrs,
            "sealed history is never rewritten on theme switch"
        );
        // WidePad margin cell (col 3 of row 0) and trailing padding follow the new theme.
        let r0 = grid.global_line(0).unwrap();
        assert_eq!(r0.wrap(), RowWrap::WidePad);
        let r0_cells = r0.to_vec();
        assert_eq!(r0_cells[0].effective_fg(&next), next.foreground);
        assert_eq!(r0_cells[1].effective_fg(&next), next.ansi(1));
        assert_eq!(r0_cells[2].effective_fg(&next), Rgb::new(10, 20, 30));
        assert_eq!(r0_cells[3].effective_fg(&next), next.foreground);
        assert_eq!(r0_cells[3].effective_bg(&next), next.background);
        let r1 = grid.global_line(1).unwrap().to_vec();
        assert_eq!(r1[0].ch, '中');
        assert_eq!(r1[0].width, 2);
        assert_eq!(r1[2].effective_bg(&next), next.background);

        // Widening back unwraps `drt中` cleanly with the updated theme.
        grid.resize(10, 2);
        assert_eq!(grid.scrollback.storage_addresses(), before_ptrs);
        let row = grid.global_line(0).unwrap().to_vec();
        assert_eq!(row[3].ch, '中');
        assert_eq!(row[3].width, 2);
        assert_eq!(row[8].effective_fg(&next), next.foreground);
        assert_eq!(row[8].effective_bg(&next), next.background);
    }

    #[test]
    fn row_wrap_reflows_across_width_height_and_theme_changes() {
        let mut t = crate::term::Terminal::new(10, 2, Theme::default());
        // Emit 20 12-char lines so earlier rows seal into compact chunks while
        // the latest rows stay in the dense tail and live screen.
        for i in 0..20 {
            t.feed(format!("abcdefghij{i:02}\r\n").as_bytes());
        }
        assert!(t.grid().scrollback_len() >= 36);
        for g in (0..36).step_by(2) {
            assert_eq!(t.grid().global_line(g).unwrap().wrap(), RowWrap::Soft);
            assert_eq!(t.grid().global_line(g + 1).unwrap().wrap(), RowWrap::None);
        }
        // Height-only resize and theme switch preserve wrap flags everywhere.
        t.resize(10, 4);
        t.set_theme(Theme::vscode());
        for g in (0..36).step_by(2) {
            assert_eq!(t.grid().global_line(g).unwrap().wrap(), RowWrap::Soft);
            assert_eq!(t.grid().global_line(g + 1).unwrap().wrap(), RowWrap::None);
        }
        // Widening to 12 unwraps every 12-char line onto a single hard-broken row!
        t.resize(12, 4);
        for g in 0..t.grid().total_lines() {
            assert_eq!(t.grid().global_line(g).unwrap().wrap(), RowWrap::None);
        }
        // Shrinking back to 10 re-wraps every 12-char line back into Soft + None pairs!
        t.resize(10, 4);
        for g in (0..36).step_by(2) {
            assert_eq!(t.grid().global_line(g).unwrap().wrap(), RowWrap::Soft);
            assert_eq!(t.grid().global_line(g + 1).unwrap().wrap(), RowWrap::None);
        }
    }
}
