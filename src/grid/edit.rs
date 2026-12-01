//! Content mutation: cursor motion, write, erase, insert/delete.

use crate::grid::unicode::{char_width, continues_cell, is_joining_modifier};

use super::{Grid, RowWrap};

impl Grid {
    /// Previous cluster lead for a potential append at the cursor.
    /// Returns `(x, y)` of the lead cell when the cursor directly follows a
    /// cluster that `c` continues (combining / ZWJ / VS / skin tone / flag).
    fn append_target(&self, c: char) -> Option<(usize, usize)> {
        if c == '\0' {
            return None;
        }
        let (lx, py) = self.previous_lead()?;
        let joining = is_joining_modifier(c);
        // Blank filler cells can take a mark on the same row, but not across
        // a fresh line start. Prepend/ZWJ/flag cases retain full boundary logic.
        let lead = &self.cells[py][lx];
        let blank = lead.ch == ' ' && lead.extra.is_none();
        if joining {
            return (!blank || py == self.cursor.y).then_some((lx, py));
        }
        (!blank && continues_cell(lead, c)).then_some((lx, py))
    }

    fn previous_lead(&self) -> Option<(usize, usize)> {
        // Locate the previous cell (same row, or end of previous row when at
        // column zero, mirroring xterm's combining-at-margin behavior).
        let (px, py) = if self.cursor.x > 0 {
            (self.cursor.x - 1, self.cursor.y)
        } else if self.cursor.y > 0 && !self.cells.is_empty() {
            (self.cols.saturating_sub(1), self.cursor.y - 1)
        } else {
            return None;
        };
        if py >= self.rows || px >= self.cols {
            return None;
        }
        // Resolve to the lead when the previous column is a continuation.
        let mut lx = px;
        if self.cells[py][px].width == 0 {
            if px == 0 {
                return None;
            }
            lx = px - 1;
            if self.cells[py][lx].width != 2 {
                return None;
            }
        } else if self.cells[py][px].width != 1 && self.cells[py][px].width != 2 {
            return None;
        }
        Some((lx, py))
    }

    /// Common scalar write, after Terminal has excluded pending wrap. No width
    /// lookup, grapheme segmentation, split-wide repair, or repeated row mutation
    /// for an ordinary ASCII pair. Everything unusual uses the general path.
    pub(crate) fn try_put_ascii(&mut self, ch: char) -> bool {
        debug_assert!(matches!(ch, ' '..='~'));
        let (x, y) = (self.cursor.x, self.cursor.y);
        if self.insert_mode
            || self.scroll_offset != 0
            || y >= self.rows
            || x + 1 >= self.cols
            || self.cells[y][x].width != 1
        {
            return false;
        }
        if let Some((px, py)) = self.previous_lead() {
            let prev = &self.cells[py][px];
            if !prev.ch.is_ascii() || prev.extra.is_some() {
                return false;
            }
        }
        let cell = super::Cell {
            ch,
            width: 1,
            ..self.placeholder_cell()
        };
        self.cells[y][x] = cell;
        self.cursor.x += 1;
        self.bump();
        true
    }

    /// Append `c` to the cluster at `(x, y)` (resolving a continuation to
    /// its lead). Used for combining marks arriving while `pending_wrap`
    /// clamps the cursor onto the last cell. Never moves the cursor.
    pub fn append_to_cell(&mut self, x: usize, y: usize, c: char) -> bool {
        if c == '\0' || y >= self.rows || x >= self.cols {
            return false;
        }
        let mut lx = x;
        if self.cells[y][x].width == 0 {
            if x == 0 {
                return false;
            }
            lx = x - 1;
            if self.cells[y][lx].width != 2 {
                return false;
            }
        }
        let lead = &self.cells[y][lx];
        if lead.width != 1 && lead.width != 2 {
            return false;
        }
        if !continues_cell(lead, c) {
            return false;
        }
        // Joining modifiers attach even to blanks (lone mark fallback).
        let lead = &mut self.cells[y][lx];
        lead.extra
            .get_or_insert_with(|| String::with_capacity(c.len_utf8()))
            .push(c);
        self.bump();
        true
    }

    /// Append `c` to the previous cluster (combining / ZWJ / flag / VS).
    /// Never advances the cursor and never changes display width, so wrap
    /// state is untouched. Returns false when there was no target.
    pub fn append_to_prev(&mut self, c: char) -> bool {
        let Some((lx, ly)) = self.append_target(c) else {
            return false;
        };
        let lead = &mut self.cells[ly][lx];
        // Keep width stable (no 1->2 promotion): wide ZWJ sequences stay 2,
        // narrow bases with VS16 stay 1 and let the shaper ligate. This
        // avoids retroactive placeholder growth at the margin.
        lead.extra
            .get_or_insert_with(|| String::with_capacity(c.len_utf8()))
            .push(c);
        self.bump();
        true
    }

    /// Clear wide halves that a write of width `w` at `(x, y)` would split.
    fn clear_split_wide(&mut self, x: usize, y: usize, w: usize) {
        if y >= self.rows {
            return;
        }
        let blank = self.erase_cell();
        // Target is the continuation of a wide char: clear its lead.
        if x < self.cols && self.cells[y][x].width == 0 && x > 0 {
            self.cells[y][x - 1] = blank.clone();
        }
        // Narrow write over a wide lead: clear its continuation.
        if w == 1 && x < self.cols && self.cells[y][x].width == 2 && x + 1 < self.cols {
            self.cells[y][x + 1] = blank.clone();
        }
        // Wide write whose second half lands on a wide lead: clear that
        // char's continuation so it doesn't dangle.
        if w == 2 && x + 1 < self.cols && self.cells[y][x + 1].width == 2 && x + 2 < self.cols {
            self.cells[y][x + 2] = blank.clone();
        }
    }

    // Append-aware entry point for tests/headless clients. Terminal already
    // resolves continuation once and uses `put_fresh_char` below.
    #[allow(dead_code)]
    pub fn put_char(&mut self, ch: char) {
        if ch == '\0' {
            return;
        }
        // Combining / ZWJ / flag continuations attach to the previous
        // cluster without moving the cursor.
        if self.append_to_prev(ch) {
            return;
        }
        self.put_fresh_char(ch);
    }

    /// Write after the caller has already ruled out a cluster append.
    /// Keep `put_char` as the append-aware entry point for direct grid users.
    pub(crate) fn put_fresh_char(&mut self, ch: char) {
        if ch == '\0' {
            return;
        }
        let mut w = char_width(ch).clamp(1, 2);
        self.stick_to_bottom();
        if self.cursor.y >= self.rows {
            self.scroll_up(1);
            self.cursor.y = self.rows.saturating_sub(1);
        }
        if self.cursor.x >= self.cols {
            if self.auto_wrap {
                self.wrap_newline(false);
            } else {
                self.cursor.x = self.cols.saturating_sub(1);
            }
        }
        // Wide char with only one column left: pad with a space and wrap,
        // matching xterm's `auto-wrap` behavior. With DECAWM off the wide
        // char degrades to narrow so the cursor stays on the last column.
        if w == 2 && self.cols >= 2 && self.cursor.x + 1 >= self.cols {
            if self.auto_wrap {
                let (cx, cy) = (self.cursor.x, self.cursor.y);
                if cx < self.cols && cy < self.rows {
                    self.cells[cy][cx] = self.erase_cell();
                }
                self.wrap_newline(true);
            } else {
                w = 1;
            }
        }
        // Insert mode (IRM): shift the line right before writing.
        if self.insert_mode
            && self.cursor.y < self.rows
            && self.cursor.x < self.cols
            && self.cursor.x + w <= self.cols
        {
            let (cx, cy) = (self.cursor.x, self.cursor.y);
            let shift = w;
            self.cells[cy][cx..].rotate_right(shift);
            let fill = self.erase_cell();
            for i in cx..(cx + shift).min(self.cols) {
                self.cells[cy][i] = fill.clone();
            }
            // A shifted wide lead at the edge loses its continuation.
            let edge_fix = self.erase_cell();
            Self::fix_row_wide(&mut self.cells[cy], &edge_fix);
        }
        if self.cursor.y < self.rows && self.cursor.x < self.cols {
            // 1-column grid can't fit a wide char: degrade to narrow.
            let w = if w == 2 && self.cols == 1 { 1 } else { w };
            let (cx, cy) = (self.cursor.x, self.cursor.y);
            self.clear_split_wide(cx, cy, w);
            self.cells[cy][cx] = super::cell::Cell {
                ch,
                extra: None,
                width: w as u8,
                fg: self.pen.fg,
                bg: self.pen.bg,
                bold: self.pen.bold,
                dim: self.pen.dim,
                italic: self.pen.italic,
                inverse: self.pen.inverse,
                strikethrough: self.pen.strikethrough,
                overline: self.pen.overline,
                underline: self.pen.underline,
                underline_color: self.pen.underline_color,
                hyperlink: self.current_hyperlink,
            };
            if w == 2 && cx + 1 < self.cols {
                self.cells[cy][cx + 1] = self.placeholder_cell();
            }
            self.cursor.x += w;
            if cx + w >= self.cols {
                // Writing the right margin resets any stale soft-wrap until a
                // subsequent character actually wraps onto the next row.
                self.cells[cy].set_wrap(RowWrap::None);
            }
            if !self.auto_wrap && self.cursor.x >= self.cols {
                // DECAWM off: stay on the last column, overwriting it.
                self.cursor.x = self.cols.saturating_sub(1);
            }
            if self.cursor.x >= self.cols {
                // Defer wrap until next printable or explicit newline handling
                // in Terminal: keep x at cols to signal pending wrap.
            }
            self.bump();
        }
    }

    pub fn handle_wrap_if_needed(&mut self) {
        if self.cursor.x >= self.cols {
            if self.auto_wrap {
                self.wrap_newline(false);
            } else {
                self.cursor.x = self.cols.saturating_sub(1);
            }
        }
    }

    /// Auto-wrap onto the next line (DECAWM), marking the current row with
    /// [`RowWrap::Soft`] or [`RowWrap::WidePad`] when the cursor advances or
    /// scrolls into a following row.
    pub(crate) fn wrap_newline(&mut self, wide_pad: bool) {
        self.stick_to_bottom();
        let wrap = if wide_pad {
            RowWrap::WidePad
        } else {
            RowWrap::Soft
        };
        let max = self.rows.saturating_sub(1);
        let top = self.scroll_top.min(max);
        let bottom = self.scroll_bottom.min(max);
        let in_region = self.rows > 0 && self.cursor.y >= top && self.cursor.y <= bottom;
        let will_advance = self.rows > 0 && (in_region || self.cursor.y + 1 < self.rows);
        if self.cursor.y < self.cells.len() {
            self.cells[self.cursor.y].set_wrap(if will_advance { wrap } else { RowWrap::None });
        }
        self.newline_inner();
    }

    pub fn newline(&mut self) {
        self.stick_to_bottom();
        if self.cursor.y < self.cells.len() {
            self.cells[self.cursor.y].set_wrap(RowWrap::None);
        }
        self.newline_inner();
    }

    fn newline_inner(&mut self) {
        self.cursor.x = 0;
        let max = self.rows.saturating_sub(1);
        let top = self.scroll_top.min(max);
        let bottom = self.scroll_bottom.min(max);
        let in_region = self.rows > 0 && self.cursor.y >= top && self.cursor.y <= bottom;
        if in_region {
            if self.cursor.y == bottom {
                if top == 0 && bottom == max {
                    // Full-screen scroll keeps history.
                    let cur_top = self.cells.remove(0);
                    let next = if self.in_alt {
                        let mut row = cur_top;
                        row.recycle(self.cols, &self.erase_cell());
                        row
                    } else {
                        self.archive_row(cur_top)
                    };
                    self.cells.push(next);
                } else {
                    self.scroll_region_up_inner(1);
                }
            } else {
                self.cursor.y += 1;
            }
        } else if self.rows > 0 {
            // Outside the margins: move down without scrolling.
            if self.cursor.y + 1 < self.rows {
                self.cursor.y += 1;
            }
        }
        self.bump();
    }

    /// Reverse index (`ESC M`): up one, scrolling the margin region down
    /// when at its top. No scroll when outside the region.
    pub fn reverse_index(&mut self) {
        self.stick_to_bottom();
        if self.rows == 0 {
            return;
        }
        let max = self.rows - 1;
        let top = self.scroll_top.min(max);
        let bottom = self.scroll_bottom.min(max);
        if self.cursor.y >= top && self.cursor.y <= bottom {
            if self.cursor.y == top {
                self.scroll_region_down_inner(1);
            } else {
                self.cursor.y -= 1;
            }
        } else if self.cursor.y > 0 {
            self.cursor.y -= 1;
        }
        self.snap_cursor_to_lead();
        self.bump();
    }

    pub fn carriage_return(&mut self) {
        self.cursor.x = 0;
        self.bump();
    }

    pub fn backspace(&mut self) {
        if self.cursor.x > 0 {
            // Step over the whole previous cluster: 2 for a wide char
            // (landing on its lead), 1 otherwise.
            let prev = self.cursor.x - 1;
            let step = if self.cursor.y < self.rows
                && prev < self.cols
                && self.cells[self.cursor.y][prev].width == 0
            {
                2
            } else if self.cursor.y < self.rows && prev < self.cols {
                self.cells[self.cursor.y][prev].width.max(1) as usize
            } else {
                1
            };
            self.cursor.x = self.cursor.x.saturating_sub(step);
            self.snap_cursor_to_lead();
            self.bump();
        }
    }

    pub fn tab(&mut self) {
        let stop = self.tab_stop.max(1);
        let next = ((self.cursor.x / stop) + 1) * stop;
        self.cursor.x = next.min(self.cols.saturating_sub(1));
        self.snap_cursor_to_lead();
        self.bump();
    }

    pub fn move_cursor(&mut self, dx: isize, dy: isize) {
        let nx = (self.cursor.x as isize + dx).clamp(0, self.cols.saturating_sub(1) as isize);
        let max_y = self.rows.saturating_sub(1) as isize;
        let ny = (self.cursor.y as isize + dy).clamp(0, max_y);
        self.cursor.x = nx as usize;
        self.cursor.y = ny as usize;
        self.snap_cursor_to_lead();
        self.clamp_cursor_to_margins();
        self.bump();
    }

    pub fn set_cursor(&mut self, x: usize, y: usize) {
        self.cursor.x = x.min(self.cols.saturating_sub(1));
        self.cursor.y = y.min(self.rows.saturating_sub(1));
        self.snap_cursor_to_lead();
        self.clamp_cursor_to_margins();
        self.bump();
    }

    /// After a range erase, dangling halves on the affected row (lead without
    /// continuation or vice versa) are repaired to spaces. Fully blanked
    /// rows need no repair, so callers scope this to the partial row only.
    fn repair_wide_row(&mut self, y: usize) {
        if y >= self.cells.len() {
            return;
        }
        let blank = self.erase_cell();
        Self::fix_row_wide(&mut self.cells[y], &blank);
    }

    pub fn erase_in_display(&mut self, mode: u16) {
        self.stick_to_bottom();
        // Only the cursor row can strand a wide half: fully blanked rows
        // are already clean, and `clear_all` fills with blanks.
        let mut repair_row: Option<usize> = None;
        match mode {
            0 => {
                // cursor to end
                let (cx, cy) = (self.cursor.x, self.cursor.y);
                if cx == 0 {
                    if cy > 0 {
                        self.cells[cy - 1].set_wrap(RowWrap::None);
                    } else if !self.in_alt {
                        self.scrollback.close_open_line();
                    }
                }
                self.cells[cy].set_wrap(RowWrap::None);
                for x in cx..self.cols {
                    self.cells[cy][x] = self.erase_cell();
                }
                for y in (cy + 1)..self.rows {
                    self.cells[y].set_wrap(RowWrap::None);
                    for x in 0..self.cols {
                        self.cells[y][x] = self.erase_cell();
                    }
                }
                repair_row = Some(cy);
            }
            1 => {
                let (cx, cy) = (self.cursor.x, self.cursor.y);
                if !self.in_alt {
                    self.scrollback.close_open_line();
                }
                for y in 0..cy {
                    self.cells[y].set_wrap(RowWrap::None);
                    for x in 0..self.cols {
                        self.cells[y][x] = self.erase_cell();
                    }
                }
                if cx.saturating_add(1) >= self.cols {
                    self.cells[cy].set_wrap(RowWrap::None);
                }
                for x in 0..=cx.min(self.cols.saturating_sub(1)) {
                    self.cells[cy][x] = self.erase_cell();
                }
                repair_row = Some(cy);
            }
            2 => {
                self.clear_all();
            }
            3 => {
                self.clear_all();
                self.clear_scrollback();
            }
            _ => {}
        }
        if let Some(y) = repair_row {
            self.repair_wide_row(y);
        }
        self.bump();
    }

    pub fn erase_in_line(&mut self, mode: u16) {
        self.stick_to_bottom();
        let y = self.cursor.y.min(self.rows.saturating_sub(1));
        match mode {
            0 => {
                if self.cursor.x == 0 {
                    if y > 0 {
                        self.cells[y - 1].set_wrap(RowWrap::None);
                    } else if !self.in_alt {
                        self.scrollback.close_open_line();
                    }
                }
                self.cells[y].set_wrap(RowWrap::None);
                for x in self.cursor.x..self.cols {
                    self.cells[y][x] = self.erase_cell();
                }
            }
            1 => {
                if y > 0 {
                    self.cells[y - 1].set_wrap(RowWrap::None);
                } else if !self.in_alt {
                    self.scrollback.close_open_line();
                }
                if self.cursor.x.saturating_add(1) >= self.cols {
                    self.cells[y].set_wrap(RowWrap::None);
                }
                for x in 0..=self.cursor.x.min(self.cols.saturating_sub(1)) {
                    self.cells[y][x] = self.erase_cell();
                }
            }
            2 => {
                if y > 0 {
                    self.cells[y - 1].set_wrap(RowWrap::None);
                } else if !self.in_alt {
                    self.scrollback.close_open_line();
                }
                self.cells[y].set_wrap(RowWrap::None);
                for x in 0..self.cols {
                    self.cells[y][x] = self.erase_cell();
                }
            }
            _ => {}
        }
        // EL touches only the cursor row; a full-grid scan is pure overhead.
        self.repair_wide_row(y);
        self.bump();
    }

    pub fn clear_all(&mut self) {
        self.stick_to_bottom();
        if !self.in_alt {
            self.scrollback.close_open_line();
        }
        let blank = self.erase_cell();
        for row in &mut self.cells {
            row.set_wrap(RowWrap::None);
            for c in row.iter_mut() {
                *c = blank.clone();
            }
        }
        self.bump();
    }

    pub fn insert_lines(&mut self, n: usize) {
        self.stick_to_bottom();
        if self.rows == 0 {
            self.bump();
            return;
        }
        let max = self.rows - 1;
        let top = self.scroll_top.min(max);
        let bottom = self.scroll_bottom.min(max);
        let y = self.cursor.y.min(max);
        // IL is a no-op when the cursor is outside the margins.
        if y < top || y > bottom {
            self.bump();
            return;
        }
        self.rotate_region(y, bottom, n, true);
        self.bump();
    }

    pub fn delete_lines(&mut self, n: usize) {
        self.stick_to_bottom();
        if self.rows == 0 {
            self.bump();
            return;
        }
        let max = self.rows - 1;
        let top = self.scroll_top.min(max);
        let bottom = self.scroll_bottom.min(max);
        let y = self.cursor.y.min(max);
        // DL is a no-op when the cursor is outside the margins.
        if y < top || y > bottom {
            self.bump();
            return;
        }
        self.cells[bottom].set_wrap(RowWrap::None);
        self.rotate_region(y, bottom, n, false);
        self.bump();
    }

    /// Insert `n` blanks at the cursor column (`ICH`, `CSI n @`).
    /// The tail of the cursor row shifts right; overflow is dropped.
    /// BCE fill, cursor stays, wide halves repaired.
    pub fn insert_chars(&mut self, n: usize) {
        self.stick_to_bottom();
        if self.rows == 0 || self.cols == 0 {
            self.bump();
            return;
        }
        let y = self.cursor.y.min(self.rows.saturating_sub(1));
        if y >= self.cells.len() {
            self.bump();
            return;
        }
        let x = self.cursor.x.min(self.cols.saturating_sub(1));
        let n = n.min(self.cols.saturating_sub(x));
        if n == 0 {
            self.bump();
            return;
        }
        if x == 0 {
            if y > 0 {
                self.cells[y - 1].set_wrap(RowWrap::None);
            } else if !self.in_alt {
                self.scrollback.close_open_line();
            }
        }
        self.cells[y].set_wrap(RowWrap::None);
        self.cells[y][x..].rotate_right(n);
        let fill = self.erase_cell();
        for i in x..(x + n).min(self.cols) {
            self.cells[y][i] = fill.clone();
        }
        let blank = self.erase_cell();
        Self::fix_row_wide(&mut self.cells[y], &blank);
        self.bump();
    }

    /// Delete `n` chars at the cursor column (`DCH`, `CSI n P`).
    /// The tail shifts left; the freed tail is BCE-filled.
    /// Cursor stays, wide halves repaired.
    pub fn delete_chars(&mut self, n: usize) {
        self.stick_to_bottom();
        if self.rows == 0 || self.cols == 0 {
            self.bump();
            return;
        }
        let y = self.cursor.y.min(self.rows.saturating_sub(1));
        if y >= self.cells.len() {
            self.bump();
            return;
        }
        let x = self.cursor.x.min(self.cols.saturating_sub(1));
        let n = n.min(self.cols.saturating_sub(x));
        if n == 0 {
            self.bump();
            return;
        }
        if x == 0 {
            if y > 0 {
                self.cells[y - 1].set_wrap(RowWrap::None);
            } else if !self.in_alt {
                self.scrollback.close_open_line();
            }
        }
        self.cells[y].set_wrap(RowWrap::None);
        self.cells[y][x..].rotate_left(n);
        let fill = self.erase_cell();
        for i in (self.cols - n)..self.cols {
            self.cells[y][i] = fill.clone();
        }
        let blank = self.erase_cell();
        Self::fix_row_wide(&mut self.cells[y], &blank);
        self.bump();
    }

    /// Erase `n` chars at the cursor column (`ECH`, `CSI n X`).
    /// Overwrites with BCE blanks without shifting; cursor stays.
    pub fn erase_chars(&mut self, n: usize) {
        self.stick_to_bottom();
        if self.rows == 0 || self.cols == 0 {
            self.bump();
            return;
        }
        let y = self.cursor.y.min(self.rows.saturating_sub(1));
        if y >= self.cells.len() {
            self.bump();
            return;
        }
        let x = self.cursor.x.min(self.cols.saturating_sub(1));
        let n = n.min(self.cols.saturating_sub(x));
        if n == 0 {
            self.bump();
            return;
        }
        if x == 0 {
            if y > 0 {
                self.cells[y - 1].set_wrap(RowWrap::None);
            } else if !self.in_alt {
                self.scrollback.close_open_line();
            }
        }
        if x.saturating_add(n) >= self.cols {
            self.cells[y].set_wrap(RowWrap::None);
        }
        let fill = self.erase_cell();
        for i in x..(x + n).min(self.cols) {
            self.cells[y][i] = fill.clone();
        }
        let blank = self.erase_cell();
        Self::fix_row_wide(&mut self.cells[y], &blank);
        self.bump();
    }
}
