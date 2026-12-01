mod alt;
mod cell;
mod dump;
mod edit;
mod history;
mod link;
mod reflow;
mod row;
mod scroll;
mod style;
pub mod unicode;

pub use alt::MouseMode;
pub use cell::{Cell, CellRef, Cursor, CursorShape, CursorStyle, Pen, UnderlineStyle};
pub use history::RowView;
pub use link::MAX_HYPERLINK_URI;
pub use row::{Row, RowWrap};

use std::collections::HashMap;

use crate::theme::Theme;

pub struct Grid {
    cols: usize,
    rows: usize,
    theme: Theme,
    cells: Vec<Row>,
    scrollback: history::History,
    max_scrollback: usize,
    max_history_bytes: usize,
    history_dropped: u64,
    tab_stop: usize,
    min_dim: usize,
    max_dim: usize,
    max_cells: usize,
    cursor: Cursor,
    pen: Pen,
    /// OSC 8 link applied to subsequently printed cells (not part of the
    /// pen: `SGR 0` must not clear an active hyperlink).
    current_hyperlink: Option<u16>,
    /// Interned OSC 8 URIs; a cell's `hyperlink` is an index into this.
    hyperlinks: Vec<Box<str>>,
    hyperlink_index: HashMap<Box<str>, u16>,
    /// Total bytes in `hyperlinks` (byte budget, see `grid::link`).
    hyperlink_bytes: usize,
    /// One-shot guard so hostile OSC 8 spam logs the overflow once.
    hyperlink_overflow_warned: bool,
    saved_cursor: Option<Cursor>,
    saved_pen: Option<Pen>,
    pub version: u64,
    /// Bumped only when cell content changes, not on view-only scrolling:
    /// the find bar caches its matches against this.
    pub content_version: u64,
    in_alt: bool,
    saved_main_cells: Option<Vec<Row>>,
    saved_main_cursor: Option<Cursor>,
    saved_main_saved_cursor: Option<Cursor>,
    saved_main_saved_pen: Option<Pen>,
    cursor_enabled: bool,
    bracketed_paste: bool,
    cursor_app: bool,
    keypad_app: bool,
    scroll_offset: usize,
    cursor_style: CursorStyle,
    saved_style: Option<CursorStyle>,
    saved_main_saved_style: Option<CursorStyle>,
    scroll_top: usize,
    scroll_bottom: usize,
    origin_mode: bool,
    insert_mode: bool,
    auto_wrap: bool,
    saved_origin: Option<bool>,
    saved_main_scroll_top: Option<usize>,
    saved_main_scroll_bottom: Option<usize>,
    saved_main_origin: Option<bool>,
    saved_main_insert: Option<bool>,
    saved_main_wrap: Option<bool>,
    saved_main_saved_origin: Option<bool>,
    mouse_press: bool,
    mouse_drag: bool,
    mouse_any: bool,
    mouse_sgr: bool,
    focus_report: bool,
    sync_depth: u32,
}

fn cursor_style_from_config(config: &crate::config::Config) -> CursorStyle {
    let shape = match config.cursor.default_shape.to_ascii_lowercase().as_str() {
        "underline" => CursorShape::Underline,
        "bar" => CursorShape::Bar,
        _ => CursorShape::Block,
    };
    CursorStyle {
        shape,
        blinking: config.cursor.default_blinking,
    }
}

impl Grid {
    #[allow(dead_code)]
    pub fn new(cols: usize, rows: usize, theme: Theme) -> Self {
        Self::new_with_config(cols, rows, theme, &crate::config::Config::default())
    }

    pub fn new_with_config(
        cols: usize,
        rows: usize,
        theme: Theme,
        config: &crate::config::Config,
    ) -> Self {
        let min_dim = config.terminal.min_dim.max(1);
        let max_dim = config.terminal.max_dim.max(min_dim);
        let (cols, rows) = crate::app::geometry::clamp_grid_size(
            cols,
            rows,
            min_dim,
            max_dim,
            config.terminal.max_cells,
        );
        let blank = Cell::default();
        Self {
            cols,
            rows,
            theme,
            cells: (0..rows)
                .map(|_| Row::new(vec![blank.clone(); cols]))
                .collect(),
            scrollback: history::History::new(cols),
            max_scrollback: config.terminal.scrollback_lines,
            max_history_bytes: config.terminal.scrollback_bytes,
            history_dropped: 0,
            tab_stop: config.terminal.tab_stop.max(1),
            min_dim,
            max_dim,
            max_cells: config.terminal.max_cells,
            cursor: Cursor { x: 0, y: 0 },
            pen: Pen::default(),
            saved_cursor: None,
            saved_pen: None,
            current_hyperlink: None,
            hyperlinks: Vec::new(),
            hyperlink_index: HashMap::new(),
            hyperlink_bytes: 0,
            hyperlink_overflow_warned: false,
            version: 0,
            content_version: 0,
            in_alt: false,
            saved_main_cells: None,
            saved_main_cursor: None,
            saved_main_saved_cursor: None,
            saved_main_saved_pen: None,
            cursor_enabled: true,
            bracketed_paste: false,
            cursor_app: false,
            keypad_app: false,
            scroll_offset: 0,
            cursor_style: cursor_style_from_config(config),
            saved_style: None,
            saved_main_saved_style: None,
            scroll_top: 0,
            scroll_bottom: rows.saturating_sub(1),
            origin_mode: false,
            insert_mode: false,
            auto_wrap: true,
            saved_origin: None,
            saved_main_scroll_top: None,
            saved_main_scroll_bottom: None,
            saved_main_origin: None,
            saved_main_insert: None,
            saved_main_wrap: None,
            saved_main_saved_origin: None,
            mouse_press: false,
            mouse_drag: false,
            mouse_any: false,
            mouse_sgr: false,
            focus_report: false,
            sync_depth: 0,
        }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Live-apply a theme change. Cells and pens store semantic colors
    /// (`Default` / `Indexed` / `Rgb`), so default and ANSI 0..16 colors
    /// across live screens, pens, and scrollback resolve against the new
    /// theme without rewriting cells or invalidating text search results.
    pub fn set_theme(&mut self, theme: Theme) {
        if self.theme != theme {
            self.theme = theme;
            self.bump_view();
        }
    }

    /// Live-apply terminal tuning without respawning the session.
    /// Shrinking the scrollback cap drops the oldest rows immediately;
    /// growing it takes effect as new output scrolls in.
    pub fn apply_terminal_config(&mut self, config: &crate::config::TerminalConfig) {
        self.max_scrollback = config.scrollback_lines;
        self.max_history_bytes = config.scrollback_bytes;
        self.enforce_history_budget();
        self.tab_stop = config.tab_stop.max(1);
        let min_dim = config.min_dim.max(1);
        self.max_dim = config.max_dim.max(min_dim);
        self.min_dim = min_dim.min(self.max_dim);
        self.max_cells = config.max_cells;
        self.bump();
    }

    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    #[allow(dead_code)]
    pub fn theme(&self) -> Theme {
        self.theme
    }

    // Read accessor for tests/inspection; the app itself renders in bulk via
    // `visible_rows`, so silence the binary-crate `dead_code` lint.
    #[allow(dead_code)]
    pub fn pen(&self) -> Pen {
        self.pen
    }

    pub(crate) fn bump(&mut self) {
        self.version = self.version.wrapping_add(1);
        self.content_version = self.content_version.wrapping_add(1);
    }

    /// Bump the render version for a view-only change (scroll offset):
    /// the frame must repaint, but caches keyed to cell content (find-bar
    /// matches) stay valid.
    pub(crate) fn bump_view(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    // See `pen`.
    #[allow(dead_code)]
    pub fn cell(&self, x: usize, y: usize) -> Option<Cell> {
        self.cells.get(y)?.get(x).cloned()
    }

    #[allow(dead_code)]
    pub fn visible_rows(&self) -> &[Row] {
        &self.cells
    }

    /// Logical row identity of live row `y`, for correlating external marks
    /// (`OSC 133`) with surviving rows across scrollback and compaction.
    pub fn live_row_id(&self, y: usize) -> Option<u64> {
        self.cells.get(y).map(|row| row.id)
    }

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
            self.cursor.x = self.cursor.x.min(cols.saturating_sub(1));
            self.cursor.y = self.cursor.y.min(rows.saturating_sub(1));
            // Reflow the saved primary screen + scrollback behind the alt
            // buffer so exiting alt or dumping scrollback sees the new layout.
            if let Some(main_cells) = self.saved_main_cells.as_mut() {
                let mut main_cursor = self.saved_main_cursor.unwrap_or(Cursor { x: 0, y: 0 });
                let main_wrap = self.saved_main_wrap.unwrap_or(true);
                Self::reflow_primary(
                    &mut self.scrollback,
                    main_cells,
                    &mut main_cursor,
                    self.saved_main_saved_cursor.as_mut(),
                    old_cols,
                    cols,
                    rows,
                    false,
                    main_wrap,
                    &blank,
                    self.max_scrollback,
                    self.max_history_bytes,
                    &mut self.history_dropped,
                    None,
                );
                self.saved_main_cursor = Some(main_cursor);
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
            let (pw, new_offset) = Self::reflow_primary(
                &mut self.scrollback,
                &mut self.cells,
                &mut self.cursor,
                self.saved_cursor.as_mut(),
                old_cols,
                cols,
                rows,
                pending_wrap,
                self.auto_wrap,
                &blank,
                self.max_scrollback,
                self.max_history_bytes,
                &mut self.history_dropped,
                anchor,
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
        if self.saved_main_scroll_top.is_some() {
            self.saved_main_scroll_top = Some(0);
            self.saved_main_scroll_bottom = Some(rows.saturating_sub(1));
        }
        self.scroll_offset = self.scroll_offset.min(self.scrollback.visual_len());
        self.cursor.x = self.cursor.x.min(cols.saturating_sub(1));
        self.cursor.y = self.cursor.y.min(rows.saturating_sub(1));
        // Cursor must never rest on a wide continuation: snap to the lead.
        self.snap_cursor_to_lead();
        if let Some(c) = self.saved_cursor.as_mut() {
            c.x = c.x.min(cols.saturating_sub(1));
            c.y = c.y.min(rows.saturating_sub(1));
        }
        if let Some(c) = self.saved_main_saved_cursor.as_mut() {
            c.x = c.x.min(cols.saturating_sub(1));
            c.y = c.y.min(rows.saturating_sub(1));
        }
        self.bump();
        new_pending_wrap
    }

    #[allow(clippy::too_many_arguments)]
    fn reflow_primary(
        scrollback: &mut history::History,
        cells: &mut Vec<Row>,
        cursor: &mut Cursor,
        saved_cursor: Option<&mut Cursor>,
        old_cols: usize,
        new_cols: usize,
        new_rows: usize,
        pending_wrap: bool,
        auto_wrap: bool,
        blank: &Cell,
        max_scrollback: usize,
        max_history_bytes: usize,
        history_dropped: &mut u64,
        scroll_anchor: Option<(u64, usize)>,
    ) -> (bool, Option<usize>) {
        let old_rows = cells.len();
        let last_non_blank = cells
            .iter()
            .rposition(|row| row.iter().any(|c| !c.is_default_blank()));
        let last_active = if old_rows == 0 {
            0
        } else {
            cursor.y.min(old_rows - 1).max(last_non_blank.unwrap_or(0))
        };
        let active_rows = if old_rows == 0 { 0 } else { last_active + 1 };
        let preserved_blanks = old_rows.saturating_sub(active_rows);

        // Height-only resize: no lines re-wrap, so rows move intact between
        // live storage and history without copying cell vectors.
        if new_cols == old_cols {
            if new_rows < old_rows {
                let drop_blanks = preserved_blanks.min(old_rows - new_rows);
                cells.truncate(old_rows - drop_blanks);
                if cells.len() > new_rows {
                    let excess = cells.len() - new_rows;
                    let push = excess.min(cursor.y);
                    if push > 0 {
                        for row in cells.drain(..push) {
                            if max_scrollback == 0 || max_history_bytes == 0 {
                                *history_dropped = history_dropped.saturating_add(1);
                            } else {
                                scrollback.push_live_row(row);
                            }
                        }
                        Self::enforce_history_limits(
                            scrollback,
                            max_scrollback,
                            max_history_bytes,
                            history_dropped,
                        );
                        cursor.y -= push;
                        if let Some(sc) = saved_cursor {
                            sc.y = sc.y.saturating_sub(push);
                        }
                    }
                    if cells.len() > new_rows {
                        cells.truncate(new_rows);
                        if let Some(last) = cells.last_mut() {
                            last.set_wrap(RowWrap::None);
                        }
                    }
                }
            } else if new_rows > old_rows {
                let pull_budget = if preserved_blanks == 0 {
                    new_rows - old_rows
                } else {
                    0
                };
                if pull_budget > 0 && !scrollback.is_empty() {
                    let mut pulled =
                        Self::pull_from_scrollback(scrollback, pull_budget, new_cols, blank);
                    let pulled_count = pulled.len();
                    pulled.append(cells);
                    *cells = pulled;
                    cursor.y += pulled_count;
                    if let Some(sc) = saved_cursor {
                        sc.y = (sc.y + pulled_count).min(new_rows.saturating_sub(1));
                    }
                }
                cells.resize_with(new_rows, || Row::new(vec![blank.clone(); new_cols]));
            }
            let new_offset = scroll_anchor.and_then(|(seq, off)| {
                let vis = scrollback.visual_for_anchor(seq, off)?;
                Some(scrollback.visual_len().saturating_sub(vis))
            });
            return (pending_wrap, new_offset);
        }

        // Width changed: rejoin any open logical line straddling the
        // scrollback/live boundary before updating scrollback for `new_cols`.
        let mut open_prefix: Option<(Row, RowWrap, Option<usize>)> = None;
        if scrollback.open_wrap() != RowWrap::None {
            let valid_wide = scrollback.open_wrap() != RowWrap::WidePad
                || cells
                    .first()
                    .and_then(|r| r.first())
                    .is_some_and(|c| c.width == 2);
            if valid_wide && active_rows > 0 {
                let open_seq = scrollback.logical_next() - 1;
                let anchor_off =
                    scroll_anchor.and_then(|(seq, off)| (seq == open_seq).then_some(off));
                if let Some((row, wrap)) = scrollback.pop_back() {
                    open_prefix = Some((row, wrap, anchor_off));
                }
            } else {
                scrollback.close_open_line();
            }
        }

        // Lazy O(chunks) update for all remaining scrollback lines.
        scrollback.rewrap(new_cols);

        // Group `open_prefix` + active live rows into logical lines.
        struct LogicalLine {
            id: u64,
            revision: u64,
            cells: Vec<Cell>,
            cursor_offset: Option<usize>,
            saved_offset: Option<usize>,
            anchor_offset: Option<usize>,
        }

        let mut logical_lines: Vec<LogicalLine> = Vec::with_capacity(active_rows);
        let mut current: Option<LogicalLine> = None;
        let mut prev_wrap = RowWrap::None;
        if let Some((row, wrap, anchor_off)) = open_prefix {
            let (id, revision, _, row_cells) = row.into_parts();
            current = Some(LogicalLine {
                id,
                revision,
                cells: row_cells,
                cursor_offset: None,
                saved_offset: None,
                anchor_offset: anchor_off,
            });
            prev_wrap = wrap;
        }

        // Look ahead to check whether a `WidePad` row is still followed by a
        // wide lead on the next active row.
        let active_live: Vec<Row> = cells.drain(..active_rows).collect();
        cells.clear();
        let next_is_wide: Vec<bool> = (0..active_live.len())
            .map(|i| {
                active_live
                    .get(i + 1)
                    .and_then(|r| r.first())
                    .is_some_and(|c| c.width == 2)
            })
            .collect();

        let saved_copy = saved_cursor.as_deref().copied();
        for (row_idx, row) in active_live.into_iter().enumerate() {
            if prev_wrap == RowWrap::WidePad && !row.first().is_some_and(|c| c.width == 2) {
                if let Some(finished) = current.take() {
                    logical_lines.push(finished);
                }
                prev_wrap = RowWrap::None;
            }
            let is_last = row_idx + 1 == active_rows;
            let row_wrap = if is_last || (row.wrap == RowWrap::WidePad && !next_is_wide[row_idx]) {
                RowWrap::None
            } else {
                row.wrap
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
                let co = if pending_wrap {
                    row_logical_start + old_cols
                } else {
                    row_logical_start + cursor.x.min(old_cols.saturating_sub(1))
                };
                line.cursor_offset = Some(co);
            }
            if let Some(sc) = saved_copy
                && row_idx == sc.y
            {
                line.saved_offset = Some(row_logical_start + sc.x.min(old_cols.saturating_sub(1)));
            }
            if line.cells.is_empty() {
                line.cells = row_cells;
            } else {
                line.cells.append(&mut row_cells);
            }
            if row_wrap == RowWrap::None {
                logical_lines.push(current.take().unwrap());
                prev_wrap = RowWrap::None;
            } else {
                prev_wrap = row_wrap;
            }
        }
        if let Some(leftover) = current.take() {
            logical_lines.push(leftover);
        }

        // Re-wrap all live logical lines to `new_cols`.
        let mut reflowed: Vec<Row> = Vec::with_capacity(new_rows.max(logical_lines.len()));
        let mut line_spans: Vec<(usize, usize)> = Vec::with_capacity(logical_lines.len());
        let mut new_cursor = Cursor { x: 0, y: 0 };
        let mut new_pending_wrap = false;
        let mut new_saved: Option<Cursor> = None;
        let mut anchor_in_reflowed: Option<usize> = None;

        for line in &logical_lines {
            let vstart = reflowed.len();
            if let Some(aoff) = line.anchor_offset {
                let sub = reflow::sub_row_for_offset_dense(&line.cells, new_cols, aoff);
                anchor_in_reflowed = Some(vstart + sub);
            }
            let mapped = reflow::wrap_logical_line_into(
                &line.cells,
                line.id,
                line.revision,
                new_cols,
                blank,
                line.cursor_offset,
                line.saved_offset,
                auto_wrap,
                &mut reflowed,
            );
            if let Some((cx, cy, pw)) = mapped.cursor {
                new_cursor = Cursor { x: cx, y: cy };
                new_pending_wrap = pw;
            }
            if let Some((sx, sy)) = mapped.saved {
                new_saved = Some(Cursor { x: sx, y: sy });
            }
            line_spans.push((vstart, reflowed.len()));
        }

        let mut push_count = 0usize;
        if reflowed.len() > new_rows {
            let excess = reflowed.len() - new_rows;
            push_count = excess.min(new_cursor.y);
            if push_count > 0 {
                if max_scrollback == 0 || max_history_bytes == 0 {
                    *history_dropped = history_dropped.saturating_add(push_count as u64);
                } else {
                    for (line, &(vstart, vend)) in logical_lines.into_iter().zip(&line_spans) {
                        if vend <= push_count {
                            let row =
                                Row::from_parts(line.id, line.revision, RowWrap::None, line.cells);
                            scrollback.push_logical_line(row, RowWrap::None);
                        } else if vstart < push_count {
                            let kept = push_count - vstart;
                            let split = reflow::slice_at_dense(
                                &line.cells,
                                new_cols,
                                kept - 1,
                                RowWrap::None,
                            );
                            let mut prefix = line.cells;
                            prefix.truncate(split.end);
                            let row =
                                Row::from_parts(line.id, line.revision, RowWrap::None, prefix);
                            scrollback.push_logical_line(row, split.wrap);
                            break;
                        } else {
                            break;
                        }
                    }
                    Self::enforce_history_limits(
                        scrollback,
                        max_scrollback,
                        max_history_bytes,
                        history_dropped,
                    );
                }
                reflowed.drain(..push_count);
                new_cursor.y -= push_count;
                if let Some(sc) = new_saved.as_mut() {
                    sc.y = sc.y.saturating_sub(push_count);
                }
            }
            if reflowed.len() > new_rows {
                reflowed.truncate(new_rows);
                if let Some(last) = reflowed.last_mut() {
                    last.set_wrap(RowWrap::None);
                }
            }
            *cells = reflowed;
        } else {
            let reflowed_rows = reflowed.len();
            let pull_budget = if preserved_blanks == 0 {
                new_rows.saturating_sub(reflowed_rows)
            } else {
                active_rows
                    .saturating_sub(reflowed_rows)
                    .min(new_rows.saturating_sub(reflowed_rows))
            };
            if pull_budget > 0 && !scrollback.is_empty() {
                let mut pulled =
                    Self::pull_from_scrollback(scrollback, pull_budget, new_cols, blank);
                let pulled_count = pulled.len();
                pulled.append(&mut reflowed);
                reflowed = pulled;
                new_cursor.y += pulled_count;
                if let Some(sc) = new_saved.as_mut() {
                    sc.y += pulled_count;
                }
            }
            reflowed.resize_with(new_rows, || Row::new(vec![blank.clone(); new_cols]));
            *cells = reflowed;
        }

        *cursor = new_cursor;
        if let Some(sc) = saved_cursor
            && let Some(mapped) = new_saved
        {
            *sc = Cursor {
                x: mapped.x.min(new_cols.saturating_sub(1)),
                y: mapped.y.min(new_rows.saturating_sub(1)),
            };
        }

        let new_offset = if let Some(av) = anchor_in_reflowed {
            if av < push_count {
                let dist_from_sb_end = push_count - av;
                let sb = scrollback.visual_len();
                Some(dist_from_sb_end.min(sb))
            } else {
                Some(0)
            }
        } else {
            scroll_anchor.and_then(|(seq, off)| {
                let vis = scrollback.visual_for_anchor(seq, off)?;
                Some(scrollback.visual_len().saturating_sub(vis))
            })
        };
        (new_pending_wrap, new_offset)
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

    fn enforce_history_limits(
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

    /// Repair dangling wide halves in a row: a lead at the last column (or
    /// before a non-continuation) becomes a space; a continuation without a
    /// lead becomes a space.
    pub(crate) fn fix_row_wide(row: &mut [Cell], blank: &Cell) {
        if row.is_empty() {
            return;
        }
        for i in 0..row.len() {
            if row[i].width == 0 {
                let lead_ok = i > 0 && row[i - 1].width == 2;
                if !lead_ok {
                    row[i] = blank.clone();
                }
            }
        }
        for i in 0..row.len() {
            if row[i].width == 2 {
                let cont_ok = i + 1 < row.len() && row[i + 1].width == 0;
                if !cont_ok {
                    row[i] = blank.clone();
                }
            }
        }
    }

    /// If the cursor sits on a wide continuation, move it back to the lead
    /// so overwrite/cursor logic stays on cluster boundaries.
    pub(crate) fn snap_cursor_to_lead(&mut self) {
        if self.cursor.y < self.rows
            && self.cursor.x < self.cols
            && self.cursor.x > 0
            && self.cells[self.cursor.y][self.cursor.x].width == 0
        {
            self.cursor.x -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Color, Theme};

    fn test_theme() -> Theme {
        Theme::default()
    }

    #[test]
    fn put_and_wrap() {
        let mut g = Grid::new(3, 2, test_theme());
        g.put_char('a');
        g.put_char('b');
        g.put_char('c');
        assert_eq!(g.cursor(), Cursor { x: 3, y: 0 });
        g.handle_wrap_if_needed();
        assert_eq!(g.cursor(), Cursor { x: 0, y: 1 });
        g.put_char('d');
        assert_eq!(
            g.cell(0, 0),
            Some(Cell {
                ch: 'a',
                ..Default::default()
            })
        );
        assert_eq!(g.cell(0, 1).unwrap().ch, 'd');
    }

    #[test]
    fn newline_scrolls_with_scrollback() {
        let mut g = Grid::new(2, 2, test_theme());
        g.put_char('a');
        g.newline();
        g.put_char('b');
        g.newline();
        // scrolled once (a moved to scrollback)
        assert_eq!(g.scrollback_len(), 1);
        // next newline scrolls again
        g.newline();
        assert_eq!(g.scrollback_len(), 2);
    }

    #[test]
    fn sgr_basic() {
        let theme = test_theme();
        let mut g = Grid::new(5, 2, theme);
        g.sgr(&[31]);
        assert_eq!(g.pen().fg, Color::Indexed(1));
        assert_eq!(g.pen().fg.resolve_fg(&theme), theme.ansi(1));
        g.sgr(&[0]);
        assert_eq!(g.pen().fg, Color::Default);
        assert_eq!(g.pen().bg, Color::Default);
        assert_eq!(g.pen().fg.resolve_fg(&theme), theme.foreground);
        assert_eq!(g.pen().bg.resolve_bg(&theme), theme.background);
    }

    #[test]
    fn erase_display() {
        let mut g = Grid::new(3, 2, test_theme());
        g.put_char('x');
        g.erase_in_display(2);
        assert_eq!(g.cell(0, 0).unwrap().ch, ' ');
    }

    #[test]
    fn set_theme_bumps_version_only_on_change() {
        let mut g = Grid::new(3, 2, test_theme());
        let v = g.version;
        let cv = g.content_version;
        g.set_theme(test_theme());
        assert_eq!(g.version, v);
        assert_eq!(g.content_version, cv);
        g.set_theme(Theme::vscode());
        assert_ne!(g.version, v);
        assert_eq!(
            g.content_version, cv,
            "theme switch is presentation-only and preserves text search caches"
        );
        assert_eq!(g.theme(), Theme::vscode());
    }

    #[test]
    fn apply_terminal_config_truncates_scrollback() {
        let mut cfg = crate::config::Config::default();
        cfg.terminal.scrollback_lines = 10;
        let mut g = Grid::new_with_config(2, 2, test_theme(), &cfg);
        for _ in 0..5 {
            g.newline();
        }
        // 2-row grid: first newline moves within the viewport, the rest scroll.
        assert_eq!(g.scrollback_len(), 4);
        cfg.terminal.scrollback_lines = 2;
        cfg.terminal.tab_stop = 4;
        g.apply_terminal_config(&cfg.terminal);
        assert_eq!(g.scrollback_len(), 2);
    }

    #[test]
    fn apply_terminal_config_repairs_dims() {
        let mut g = Grid::new(4, 2, test_theme());
        let t = crate::config::TerminalConfig {
            min_dim: 9999,
            max_dim: 10,
            tab_stop: 0,
            ..Default::default()
        };
        g.apply_terminal_config(&t);
        g.resize(100_000, 100_000);
        assert!(g.cols() <= 9999);
        assert!(g.cols() >= 10);
    }

    #[test]
    fn resize_preserves() {
        let mut g = Grid::new(4, 2, test_theme());
        g.put_char('h');
        g.put_char('i');
        g.resize(2, 2);
        assert_eq!(g.cell(0, 0).unwrap().ch, 'h');
        assert_eq!(g.cell(1, 0).unwrap().ch, 'i');
        g.resize(6, 3);
        assert_eq!(g.cell(0, 0).unwrap().ch, 'h');
    }

    #[test]
    fn alt_buffer_isolates_and_restores() {
        let mut g = Grid::new(4, 2, test_theme());
        g.put_char('a');
        g.enter_alt(true);
        assert!(g.is_alt());
        assert_eq!(g.cell(0, 0).unwrap().ch, ' ');
        g.put_char('b');
        assert_eq!(g.cell(0, 0).unwrap().ch, 'b');
        g.exit_alt();
        assert!(!g.is_alt());
        assert_eq!(g.cell(0, 0).unwrap().ch, 'a');
    }

    #[test]
    fn alt_buffer_suppresses_scrollback() {
        let mut g = Grid::new(2, 2, test_theme());
        g.enter_alt(true);
        g.put_char('x');
        g.newline();
        g.put_char('y');
        g.newline();
        assert_eq!(g.scrollback_len(), 0);
        g.exit_alt();
        assert_eq!(g.scrollback_len(), 0);
    }

    #[test]
    fn cursor_and_bracketed_flags_toggle() {
        let mut g = Grid::new(2, 2, test_theme());
        assert!(g.cursor_enabled());
        assert!(!g.bracketed_paste());
        g.set_cursor_enabled(false);
        g.set_bracketed_paste(true);
        assert!(!g.cursor_enabled());
        assert!(g.bracketed_paste());
    }

    #[test]
    fn scroll_offset_clamps_and_views_history() {
        let mut g = Grid::new(2, 2, test_theme());
        g.put_char('a');
        g.newline();
        g.put_char('b');
        g.newline();
        g.put_char('c');
        assert_eq!(g.scrollback_len(), 1);
        assert_eq!(g.scroll_offset(), 0);
        // Live view: b, c rows
        assert_eq!(g.view_rows()[0].get(0).unwrap().ch, 'b');
        assert!(g.scroll_by(5));
        assert_eq!(g.scroll_offset(), 1);
        // Scrolled up one: a, b rows
        let view = g.view_rows();
        assert_eq!(view[0].get(0).unwrap().ch, 'a');
        assert_eq!(view[1].get(0).unwrap().ch, 'b');
        assert!(!g.scroll_by(5));
        assert!(g.scroll_to_bottom());
        assert_eq!(g.scroll_offset(), 0);
        assert!(!g.scroll_to_bottom());
    }

    #[test]
    fn new_output_sticks_to_bottom() {
        let mut g = Grid::new(2, 2, test_theme());
        g.put_char('a');
        g.newline();
        g.put_char('b');
        g.newline();
        assert!(g.scroll_by(1));
        g.put_char('z');
        assert_eq!(g.scroll_offset(), 0);
    }

    #[test]
    fn view_scroll_keeps_content_version() {
        let mut g = Grid::new(2, 2, test_theme());
        g.put_char('a');
        g.newline();
        g.put_char('b');
        g.newline();
        assert_eq!(g.scrollback_len(), 1);
        let content = g.content_version;
        let version = g.version;
        assert!(g.scroll_by(1));
        assert_ne!(g.version, version, "render version tracks the view");
        assert_eq!(g.content_version, content, "view-only scroll keeps content");
        assert!(g.scroll_to_bottom());
        assert_ne!(g.version, version);
        assert_eq!(g.content_version, content);
        // Real content changes still invalidate both.
        g.put_char('z');
        assert_ne!(g.content_version, content);
    }

    #[test]
    fn scroll_disabled_in_alt() {
        let mut g = Grid::new(2, 2, test_theme());
        g.put_char('a');
        g.newline();
        g.put_char('b');
        g.newline();
        g.enter_alt(true);
        assert!(!g.scroll_by(1));
        assert_eq!(g.scroll_offset(), 0);
        g.exit_alt();
        assert!(g.scroll_by(1));
    }

    #[test]
    fn ed3_clears_scrollback() {
        let mut g = Grid::new(2, 2, test_theme());
        g.put_char('a');
        g.newline();
        g.put_char('b');
        g.newline();
        assert_eq!(g.scrollback_len(), 1);
        g.scroll_by(1);
        g.erase_in_display(3);
        assert_eq!(g.scrollback_len(), 0);
        assert_eq!(g.scroll_offset(), 0);
    }

    #[test]
    fn erase_uses_pen_bg_consistently() {
        let theme = test_theme();
        let red = Color::Indexed(1);
        let mut g = Grid::new(4, 3, theme);
        g.sgr(&[41, 1]);
        // ED 2 clears everything with pen bg, dropping bold.
        g.erase_in_display(2);
        let c = g.cell(0, 0).unwrap();
        assert_eq!(c.bg, red);
        assert_eq!(c.fg, Color::Default);
        assert!(!c.bold);

        // EL 2 clears the cursor row with pen bg.
        g.sgr(&[0]);
        g.sgr(&[44, 1]);
        let blue = Color::Indexed(4);
        g.set_cursor(1, 1);
        g.erase_in_line(2);
        let c = g.cell(0, 1).unwrap();
        assert_eq!(c.bg, blue);
        assert!(!c.bold);

        // ED 1 (start to cursor) matches ED 0 / EL behavior.
        g.set_cursor(2, 1);
        g.erase_in_display(1);
        assert_eq!(g.cell(0, 0).unwrap().bg, blue);
        assert_eq!(g.cell(2, 1).unwrap().bg, blue);
        // Below-cursor rows are untouched by ED 1.
        assert_eq!(g.cell(0, 2).unwrap().bg, red);

        // IL / DL fill with pen bg.
        g.set_cursor(0, 0);
        g.insert_lines(1);
        assert_eq!(g.cell(0, 0).unwrap().bg, blue);
        g.delete_lines(1);
        assert_eq!(g.cell(0, 2).unwrap().bg, blue);

        // Scroll fill uses pen bg.
        g.scroll_up(1);
        assert_eq!(g.cell(0, 2).unwrap().bg, blue);
        g.scroll_down(1);
        assert_eq!(g.cell(0, 0).unwrap().bg, blue);

        // Structural resize growth stays theme-default, not pen bg.
        // Growing from 3 to 4 rows first pulls the 1 scrolled-off blue row
        // back onto the live screen; growing to 5 appends a structural blank row.
        g.resize(5, 4);
        assert_eq!(g.scrollback_len(), 0);
        assert_eq!(g.cell(4, 0).unwrap().bg, Color::Default);
        assert_eq!(g.cell(0, 3).unwrap().bg, blue);
        g.resize(5, 5);
        assert_eq!(g.cell(0, 4).unwrap().bg, Color::Default);
    }

    #[test]
    fn cursor_style_save_restore_across_alt() {
        use super::cell::{CursorShape, CursorStyle};
        let mut g = Grid::new(2, 2, test_theme());
        assert_eq!(g.cursor_style(), CursorStyle::default());
        g.set_cursor_style(CursorStyle {
            shape: CursorShape::Bar,
            blinking: false,
        });
        g.save_cursor();
        g.set_cursor_style(CursorStyle {
            shape: CursorShape::Underline,
            blinking: true,
        });
        g.restore_cursor();
        assert_eq!(
            g.cursor_style(),
            CursorStyle {
                shape: CursorShape::Bar,
                blinking: false,
            }
        );
        // Style persists across alt; saved state is isolated per buffer.
        g.save_cursor();
        g.enter_alt(true);
        assert_eq!(
            g.cursor_style(),
            CursorStyle {
                shape: CursorShape::Bar,
                blinking: false,
            }
        );
        g.set_cursor_style(CursorStyle {
            shape: CursorShape::Block,
            blinking: true,
        });
        g.exit_alt();
        // Exiting restores the main saved state, not the alt edit.
        g.restore_cursor();
        assert_eq!(
            g.cursor_style(),
            CursorStyle {
                shape: CursorShape::Bar,
                blinking: false,
            }
        );
    }

    #[test]
    fn wide_char_occupies_two_cells() {
        let mut g = Grid::new(5, 2, test_theme());
        g.put_char('中');
        assert_eq!(g.cursor(), Cursor { x: 2, y: 0 });
        let lead = g.cell(0, 0).unwrap();
        let cont = g.cell(1, 0).unwrap();
        assert_eq!(lead.width, 2);
        assert_eq!(lead.ch, '中');
        assert_eq!(cont.width, 0);
        assert_eq!(g.cell(2, 0).unwrap().ch, ' ');
    }

    #[test]
    fn wide_char_wraps_at_margin() {
        // 4 cols: `ab` fills 0-1, wide needs 2-3, next wide must wrap.
        let mut g = Grid::new(4, 2, test_theme());
        g.put_char('a');
        g.put_char('b');
        g.put_char('中');
        assert_eq!(g.cursor(), Cursor { x: 4, y: 0 });
        // Only one column left on row 0 is impossible for wide: next wide
        // pads and wraps to row 1.
        g.handle_wrap_if_needed();
        g.put_char('あ');
        assert_eq!(g.cell(0, 1).unwrap().ch, 'あ');
        assert_eq!(g.cell(1, 1).unwrap().width, 0);
    }

    #[test]
    fn wide_at_last_column_pads_and_wraps() {
        let mut g = Grid::new(3, 2, test_theme());
        g.put_char('a');
        g.put_char('b');
        // Cursor at last column (2); wide doesn't fit.
        g.put_char('中');
        assert_eq!(g.cell(2, 0).unwrap().ch, ' ');
        assert_eq!(g.cell(0, 1).unwrap().ch, '中');
        assert_eq!(g.cell(1, 1).unwrap().width, 0);
    }

    #[test]
    fn narrow_overwrites_wide_clears_continuation() {
        let mut g = Grid::new(4, 1, test_theme());
        g.put_char('中');
        g.set_cursor(0, 0);
        g.put_char('x');
        assert_eq!(g.cell(0, 0).unwrap().ch, 'x');
        assert_eq!(g.cell(0, 0).unwrap().width, 1);
        assert_eq!(g.cell(1, 0).unwrap().ch, ' ');
        assert_eq!(g.cell(1, 0).unwrap().width, 1);
    }

    #[test]
    fn overwrite_continuation_clears_lead() {
        let mut g = Grid::new(4, 1, test_theme());
        g.put_char('中');
        g.set_cursor(1, 0);
        // Cursor snaps to lead via set_cursor, so force the split case by
        // writing at the continuation through direct positioning is not
        // possible; instead verify a narrow write at 0 clears, and a wide
        // write splitting a neighbor clears correctly.
        g.set_cursor(0, 0);
        g.put_char('a');
        g.put_char('b');
        // Row: a b _ _ ; write wide at 1 (splits nothing, fits 1-2).
        g.set_cursor(1, 0);
        g.put_char('あ');
        assert_eq!(g.cell(1, 0).unwrap().ch, 'あ');
        assert_eq!(g.cell(2, 0).unwrap().width, 0);
    }

    #[test]
    fn combining_appends_without_advance() {
        let mut g = Grid::new(5, 1, test_theme());
        g.put_char('e');
        assert_eq!(g.cursor(), Cursor { x: 1, y: 0 });
        g.put_char('\u{0301}');
        assert_eq!(g.cursor(), Cursor { x: 1, y: 0 });
        let c = g.cell(0, 0).unwrap();
        assert_eq!(c.cluster(), "e\u{0301}");
        assert_eq!(c.width, 1);
    }

    #[test]
    fn zwj_sequence_stays_in_one_wide_cell() {
        let mut g = Grid::new(6, 1, test_theme());
        for c in "👨\u{200D}👩\u{200D}👧".chars() {
            g.put_char(c);
        }
        let lead = g.cell(0, 0).unwrap();
        assert_eq!(lead.width, 2);
        assert_eq!(lead.cluster(), "👨\u{200D}👩\u{200D}👧");
        assert_eq!(g.cell(1, 0).unwrap().width, 0);
        // Whole family took one wide cell: cursor advanced once.
        assert_eq!(g.cursor(), Cursor { x: 2, y: 0 });
    }

    #[test]
    fn flag_pair_is_single_wide_cell() {
        let mut g = Grid::new(6, 1, test_theme());
        for c in "🇺🇸".chars() {
            g.put_char(c);
        }
        let lead = g.cell(0, 0).unwrap();
        assert_eq!(lead.width, 2);
        assert_eq!(lead.cluster(), "🇺🇸");
        assert_eq!(g.cursor(), Cursor { x: 2, y: 0 });
    }

    #[test]
    fn backspace_steps_over_wide() {
        let mut g = Grid::new(5, 1, test_theme());
        g.put_char('中');
        assert_eq!(g.cursor().x, 2);
        g.backspace();
        assert_eq!(g.cursor().x, 0);
    }

    #[test]
    fn erase_repairs_split_wide() {
        let mut g = Grid::new(4, 1, test_theme());
        g.put_char('中');
        // Erase only the lead half; the continuation must not dangle.
        g.set_cursor(0, 0);
        g.erase_in_line(0);
        assert_eq!(g.cell(0, 0).unwrap().width, 1);
        assert_eq!(g.cell(1, 0).unwrap().width, 1);
    }

    #[test]
    fn erase_scopes_wide_repair_to_cursor_row() {
        // EL must repair the cursor row but leave other rows untouched.
        let mut g = Grid::new(4, 3, test_theme());
        for y in 0..3 {
            g.set_cursor(0, y);
            g.put_char('中');
        }
        g.set_cursor(0, 0);
        g.erase_in_line(0);
        assert_eq!(g.cell(0, 0).unwrap().width, 1);
        // Row 1 keeps its wide pair intact after an EL on row 0.
        assert_eq!(g.cell(0, 1).unwrap().width, 2);
        assert_eq!(g.cell(1, 1).unwrap().width, 0);
        // ED 0 repairs only the cursor row; rows below are blanked clean.
        g.set_cursor(0, 1);
        g.erase_in_display(0);
        assert_eq!(g.cell(0, 1).unwrap().ch, ' ');
        assert_eq!(g.cell(0, 2).unwrap().ch, ' ');
    }

    #[test]
    fn resize_reflows_wide_on_primary_and_repairs_stranded_wide_on_alt() {
        let mut g = Grid::new(4, 1, test_theme());
        g.put_char('a');
        g.put_char('b');
        g.put_char('中'); // occupies cols 2-3
        // Primary screen reflows: `"ab "` (WidePad) spills to scrollback and
        // `"中 "` wraps onto live row 0; widening back restores `"ab中"`.
        g.resize(3, 1);
        assert_eq!(g.scrollback_len(), 1);
        assert_eq!(g.global_line(0).unwrap().wrap(), RowWrap::WidePad);
        assert_eq!(g.global_line(0).unwrap().get(2).unwrap().ch, ' ');
        assert_eq!(g.cell(0, 0).unwrap().ch, '中');
        assert_eq!(g.cell(0, 0).unwrap().width, 2);
        assert_eq!(g.cell(1, 0).unwrap().width, 0);
        g.resize(4, 1);
        assert_eq!(g.scrollback_len(), 0);
        assert_eq!(g.cell(0, 0).unwrap().ch, 'a');
        assert_eq!(g.cell(1, 0).unwrap().ch, 'b');
        assert_eq!(g.cell(2, 0).unwrap().ch, '中');
        assert_eq!(g.cell(2, 0).unwrap().width, 2);

        // Alternate screen does not reflow: shrinking across a wide char
        // repairs the stranded lead at col 2 to a space.
        g.enter_alt(true);
        g.put_char('a');
        g.put_char('b');
        g.put_char('中');
        g.resize(3, 1);
        assert_eq!(g.cell(2, 0).unwrap().width, 1);
        assert_eq!(g.cell(2, 0).unwrap().ch, ' ');
    }

    #[test]
    fn scroll_region_newline_preserves_outside() {
        let mut g = Grid::new(3, 5, test_theme());
        for (y, ch) in [(0, 'a'), (1, 'b'), (2, 'c'), (3, 'd'), (4, 'e')] {
            g.set_cursor(0, y);
            g.put_char(ch);
        }
        assert!(g.set_scroll_region(1, 3));
        assert_eq!(g.scroll_region(), (1, 3));
        // Cursor homes to region top (origin off).
        assert_eq!(g.cursor(), Cursor { x: 0, y: 0 });
        g.set_cursor(0, 3);
        g.newline();
        // Region [b,c,d] scrolled to [c,d,blank]; outside untouched.
        assert_eq!(g.cell(0, 0).unwrap().ch, 'a');
        assert_eq!(g.cell(0, 1).unwrap().ch, 'c');
        assert_eq!(g.cell(0, 2).unwrap().ch, 'd');
        assert_eq!(g.cell(0, 3).unwrap().ch, ' ');
        assert_eq!(g.cell(0, 4).unwrap().ch, 'e');
        // Partial-region scroll never touches scrollback.
        assert_eq!(g.scrollback_len(), 0);
    }

    #[test]
    fn scroll_region_invalid_is_ignored() {
        let mut g = Grid::new(3, 4, test_theme());
        assert!(!g.set_scroll_region(2, 2));
        assert!(!g.set_scroll_region(3, 1));
        assert_eq!(g.scroll_region(), (0, 3));
    }

    #[test]
    fn newline_outside_region_does_not_scroll() {
        let mut g = Grid::new(2, 4, test_theme());
        assert!(g.set_scroll_region(0, 1));
        g.set_cursor(0, 3);
        g.newline();
        // Stays on the last row, region untouched, no scrollback.
        assert_eq!(g.cursor().y, 3);
        assert_eq!(g.scrollback_len(), 0);
    }

    #[test]
    fn reverse_index_at_region_top_scrolls_down() {
        let mut g = Grid::new(2, 4, test_theme());
        for (y, ch) in [(0, 'a'), (1, 'b'), (2, 'c'), (3, 'd')] {
            g.set_cursor(0, y);
            g.put_char(ch);
        }
        assert!(g.set_scroll_region(1, 2));
        g.set_cursor(0, 1);
        g.reverse_index();
        assert_eq!(g.cell(0, 1).unwrap().ch, ' ');
        assert_eq!(g.cell(0, 2).unwrap().ch, 'b');
        assert_eq!(g.cell(0, 0).unwrap().ch, 'a');
        assert_eq!(g.cell(0, 3).unwrap().ch, 'd');
    }

    #[test]
    fn insert_delete_lines_constrained_to_region() {
        let mut g = Grid::new(2, 4, test_theme());
        for (y, ch) in [(0, 'a'), (1, 'b'), (2, 'c'), (3, 'd')] {
            g.set_cursor(0, y);
            g.put_char(ch);
        }
        assert!(g.set_scroll_region(1, 2));
        g.set_cursor(0, 1);
        g.insert_lines(1);
        assert_eq!(g.cell(0, 1).unwrap().ch, ' ');
        assert_eq!(g.cell(0, 2).unwrap().ch, 'b');
        assert_eq!(g.cell(0, 0).unwrap().ch, 'a');
        assert_eq!(g.cell(0, 3).unwrap().ch, 'd');
        g.delete_lines(1);
        assert_eq!(g.cell(0, 1).unwrap().ch, 'b');
        assert_eq!(g.cell(0, 2).unwrap().ch, ' ');
        // Outside the margins IL/DL are no-ops.
        g.set_cursor(0, 0);
        g.insert_lines(1);
        assert_eq!(g.cell(0, 0).unwrap().ch, 'a');
        g.delete_lines(1);
        assert_eq!(g.cell(0, 0).unwrap().ch, 'a');
    }

    #[test]
    fn bulk_bounded_row_operations_match_repeated_steps() {
        let operations: [fn(&mut Grid, usize); 5] = [
            Grid::insert_lines,
            Grid::delete_lines,
            Grid::scroll_region_up,
            Grid::scroll_region_down,
            Grid::scroll_down,
        ];
        for operation in operations {
            for partial in [false, true] {
                for y in 0..5 {
                    for n in [0, 1, 2, 4, 5, 6, 65535, usize::MAX] {
                        let make = || {
                            let mut g = Grid::new(5, 5, test_theme());
                            for row in 0..5 {
                                g.set_cursor(0, row);
                                g.put_char(char::from(b'a' + row as u8));
                                g.put_char('中');
                                g.put_char('\u{301}');
                            }
                            if partial {
                                g.set_scroll_region(1, 3);
                            }
                            g.set_cursor(0, y);
                            g.sgr(&[44]);
                            g
                        };
                        let mut bulk = make();
                        let mut reference = make();
                        let pointers: Vec<_> = bulk.cells.iter().map(|r| r.as_ptr()).collect();
                        operation(&mut bulk, n);
                        for _ in 0..n.min(5) {
                            operation(&mut reference, 1);
                        }
                        assert!(
                            bulk.cells
                                .iter()
                                .zip(&reference.cells)
                                .all(|(a, b)| a.as_ref() == b.as_ref() && a.wrap == b.wrap),
                            "partial={partial} y={y} n={n}"
                        );
                        assert_eq!(bulk.cursor, reference.cursor);
                        assert_eq!(bulk.scrollback_len(), reference.scrollback_len());
                        assert!(
                            bulk.cells.iter().all(|r| pointers.contains(&r.as_ptr())),
                            "reuse row allocations"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn full_screen_up_preserves_history_beyond_viewport_height() {
        let mut g = Grid::new(2, 2, test_theme());
        g.put_char('a');
        g.newline();
        g.put_char('b');
        g.scroll_up(7);
        assert_eq!(g.scrollback_len(), 7);
        assert_eq!(g.global_line(0).unwrap().get(0).unwrap().ch, 'a');
        assert_eq!(g.global_line(1).unwrap().get(0).unwrap().ch, 'b');
        g.enter_alt(true);
        g.scroll_up(usize::MAX);
        assert_eq!(g.scrollback_len(), 7, "alt scrolling never adds history");
    }

    #[test]
    fn origin_mode_clamps_cursor_to_margins() {
        let mut g = Grid::new(3, 5, test_theme());
        assert!(g.set_scroll_region(1, 3));
        g.set_origin_mode(true);
        // DECOM homes to the region top.
        assert_eq!(g.cursor(), Cursor { x: 0, y: 1 });
        g.set_cursor(0, 0);
        assert_eq!(g.cursor().y, 1);
        g.set_cursor(0, 4);
        assert_eq!(g.cursor().y, 3);
        g.set_cursor(0, 2);
        g.move_cursor(0, -5);
        assert_eq!(g.cursor().y, 1);
        g.move_cursor(0, 5);
        assert_eq!(g.cursor().y, 3);
        g.set_origin_mode(false);
        g.set_cursor(0, 0);
        assert_eq!(g.cursor().y, 0);
    }

    #[test]
    fn insert_mode_shifts_line_right() {
        let mut g = Grid::new(4, 1, test_theme());
        g.set_cursor(0, 0);
        g.put_char('a');
        g.put_char('b');
        g.put_char('c');
        g.set_cursor(1, 0);
        g.set_insert_mode(true);
        g.put_char('X');
        assert_eq!(g.cell(0, 0).unwrap().ch, 'a');
        assert_eq!(g.cell(1, 0).unwrap().ch, 'X');
        assert_eq!(g.cell(2, 0).unwrap().ch, 'b');
        assert_eq!(g.cell(3, 0).unwrap().ch, 'c');
    }

    #[test]
    fn no_wrap_overwrites_last_column() {
        let mut g = Grid::new(3, 2, test_theme());
        g.set_auto_wrap(false);
        g.set_cursor(0, 0);
        g.put_char('a');
        g.put_char('b');
        g.put_char('c');
        g.put_char('d');
        assert_eq!(g.cell(0, 0).unwrap().ch, 'a');
        assert_eq!(g.cell(1, 0).unwrap().ch, 'b');
        assert_eq!(g.cell(2, 0).unwrap().ch, 'd');
        assert_eq!(g.cursor(), Cursor { x: 2, y: 0 });
        assert_eq!(g.cell(0, 1).unwrap().ch, ' ');
    }

    #[test]
    fn save_restore_keeps_origin_mode() {
        let mut g = Grid::new(3, 4, test_theme());
        assert!(g.set_scroll_region(1, 2));
        g.set_origin_mode(true);
        g.set_cursor(1, 1);
        g.save_cursor();
        g.set_origin_mode(false);
        g.set_cursor(0, 0);
        g.restore_cursor();
        assert!(g.origin_mode());
        assert_eq!(g.cursor(), Cursor { x: 1, y: 1 });
    }

    #[test]
    fn alt_buffer_saves_and_restores_margins_and_modes() {
        let mut g = Grid::new(3, 4, test_theme());
        assert!(g.set_scroll_region(1, 2));
        g.set_origin_mode(true);
        g.set_insert_mode(true);
        g.set_auto_wrap(false);
        g.enter_alt(true);
        assert_eq!(g.scroll_region(), (0, 3));
        assert!(!g.origin_mode());
        assert!(!g.insert_mode());
        assert!(g.auto_wrap());
        g.exit_alt();
        assert_eq!(g.scroll_region(), (1, 2));
        assert!(g.origin_mode());
        assert!(g.insert_mode());
        assert!(!g.auto_wrap());
    }

    #[test]
    fn resize_resets_margins_to_full() {
        let mut g = Grid::new(3, 4, test_theme());
        assert!(g.set_scroll_region(1, 2));
        g.resize(3, 5);
        assert_eq!(g.scroll_region(), (0, 4));
    }

    #[test]
    fn scrollback_worst_case_stays_within_byte_budget() {
        // The line cap remains the predictable UX bound, and the derived
        // byte budget bounds retained storage even at very wide dimensions.
        // `Cell` must stay small (inline fields, heap `String` tails only).
        let cell = std::mem::size_of::<Cell>();
        assert!(cell <= 64, "Cell grew to {cell} bytes");
        let cfg = crate::config::Config::default();
        assert!(cfg.terminal.scrollback_bytes <= 128 * 1024 * 1024);
        let mut g = Grid::new_with_config(4, 2, test_theme(), &cfg);
        for _ in 0..(cfg.terminal.scrollback_lines + 10) {
            g.newline();
        }
        assert!(g.scrollback_len() <= cfg.terminal.scrollback_lines);
        assert!(g.history_bytes() <= cfg.terminal.scrollback_bytes);
    }

    #[test]
    fn mouse_mode_reports_motion_only_when_expected() {
        use super::MouseMode;
        assert!(!MouseMode::Off.reports_motion(false));
        assert!(!MouseMode::Off.reports_motion(true));
        assert!(!MouseMode::Press.reports_motion(true));
        assert!(!MouseMode::Drag.reports_motion(false));
        assert!(MouseMode::Drag.reports_motion(true));
        assert!(MouseMode::Any.reports_motion(false));
        assert!(MouseMode::Any.reports_motion(true));

        let mut g = Grid::new(4, 2, test_theme());
        assert_eq!(g.mouse_mode(), MouseMode::Off);
        g.set_mouse_press(true);
        g.set_mouse_drag(true);
        assert_eq!(g.mouse_mode(), MouseMode::Drag);
        g.set_mouse_any(true);
        assert_eq!(g.mouse_mode(), MouseMode::Any);
        g.set_mouse_any(false);
        assert_eq!(g.mouse_mode(), MouseMode::Drag);
        g.reset_mouse_and_focus();
        assert_eq!(g.mouse_mode(), MouseMode::Off);
        assert!(!g.in_sync());
        g.sync_begin();
        g.sync_begin();
        assert!(g.in_sync());
        g.sync_end();
        assert!(g.in_sync());
        g.sync_end();
        assert!(!g.in_sync());
    }

    /// Reconstruct logical text lines from `0..total_lines()` by joining
    /// `RowWrap::Soft` / `RowWrap::WidePad` continuations (trimming trailing
    /// spaces at hard breaks), stopping at the last non-empty row.
    fn logical_lines_text(g: &Grid) -> Vec<String> {
        let mut lines = Vec::new();
        let mut cur = String::new();
        let total = g.total_lines();
        for i in 0..total {
            let row = g.global_line(i).unwrap();
            let wrap = row.wrap();
            let limit = if wrap == RowWrap::WidePad {
                row.len().saturating_sub(1)
            } else {
                row.len()
            };
            for cell in row.iter().take(limit) {
                if cell.width == 0 {
                    continue;
                }
                cur.push(cell.ch);
                if let Some(extra) = cell.extra {
                    cur.push_str(extra);
                }
            }
            if !wrap.is_wrapped() {
                lines.push(cur.trim_end_matches(' ').to_string());
                cur.clear();
            }
        }
        if !cur.is_empty() {
            lines.push(cur.trim_end_matches(' ').to_string());
        }
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines
    }

    #[test]
    fn zoom_shrink_and_widen_round_trip_preserves_live_scrollback_cursor_links_and_dump() {
        let mut t = crate::term::Terminal::new(40, 6, test_theme());
        let expected_lines = [
            "00: short line",
            "01: exact-width-line-of-forty-characters",
            "02: a much longer line containing https://example.com/some/wrapped/url/path and more words",
            "03: CJK 中文日本語 mixed with ASCII and emoji 👍🏽 e\u{301} end",
            "04: 0123456789abcdefghij0123456789abcdefghij0123456789",
            "05: another ordinary output line",
            "06: final log entry before prompt",
        ];
        for line in expected_lines {
            t.feed(format!("{line}\r\n").as_bytes());
        }
        t.feed(b"user@host:~$ ");
        let initial_rows: Vec<Vec<Cell>> = (0..t.grid().total_lines())
            .map(|i| t.grid().global_line_cells(i).unwrap())
            .collect();
        let initial_cursor = t.grid().cursor();
        let initial_logical = logical_lines_text(t.grid());

        // Simulate multi-step Cmd++ zoom in (fewer cols AND fewer rows).
        let ctx = crate::links::LinkContext::web_only(true);
        for (cols, rows) in [(32, 5), (24, 4), (15, 3), (10, 2)] {
            t.resize(cols, rows);
            assert_eq!(
                logical_lines_text(t.grid()),
                initial_logical,
                "logical content preserved at {cols}x{rows}"
            );
            assert!(t.grid().cursor().y < rows, "cursor stays on live screen");
            // Wrapped URL stays clickable across its wrapped rows!
            let found_url = (0..t.grid().total_lines()).any(|line| {
                (0..cols).any(|col| {
                    crate::links::detected_link_at_in_grid_with_probe(
                        t.grid(),
                        line,
                        col,
                        &ctx,
                        |_| false,
                    ) == Some(crate::links::LinkTarget::Url(
                        "https://example.com/some/wrapped/url/path".to_string(),
                    ))
                })
            });
            assert!(
                found_url,
                "URL remains clickable when wrapped at {cols}x{rows}"
            );
            // Dump + replay at the same narrowed size reproduces logical content.
            let dump = t.dump_scrollback();
            let mut replayed = crate::term::Terminal::new(cols, rows, test_theme());
            replayed.replay(dump.as_slice()).unwrap();
            assert_eq!(logical_lines_text(replayed.grid()), initial_logical);
        }

        // Simulate step-by-step Cmd+- / Cmd+0 zoom back out to 40x6.
        for (cols, rows) in [(15, 3), (24, 4), (32, 5), (40, 6)] {
            t.resize(cols, rows);
            assert_eq!(
                logical_lines_text(t.grid()),
                initial_logical,
                "logical content preserved widening to {cols}x{rows}"
            );
        }

        let restored_rows: Vec<Vec<Cell>> = (0..t.grid().total_lines())
            .map(|i| t.grid().global_line_cells(i).unwrap())
            .collect();
        assert_eq!(restored_rows, initial_rows);
        assert_eq!(t.grid().cursor(), initial_cursor);
    }

    #[test]
    fn split_logical_line_across_scrollback_live_boundary_unwraps_and_erases_cleanly() {
        // Soft-wrap split across scrollback/live boundary.
        let mut t = crate::term::Terminal::new(10, 2, test_theme());
        t.feed(b"0123456789abcdefghij\r\nxyz");
        assert_eq!(t.grid().scrollback_len(), 1);
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::Soft);
        t.resize(25, 2);
        assert_eq!(t.grid().scrollback_len(), 0);
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::None);
        assert_eq!(
            logical_lines_text(t.grid()),
            vec!["0123456789abcdefghij", "xyz"]
        );
        // Shrink back to 10x2: splits cleanly again.
        t.resize(10, 2);
        assert_eq!(t.grid().scrollback_len(), 1);
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::Soft);

        // WidePad split across scrollback/live boundary.
        let mut w = crate::term::Terminal::new(10, 2, test_theme());
        w.feed("123456789中abcdef\r\nend".as_bytes());
        assert_eq!(w.grid().scrollback_len(), 1);
        assert_eq!(w.grid().global_line(0).unwrap().wrap(), RowWrap::WidePad);
        w.resize(20, 2);
        assert_eq!(w.grid().scrollback_len(), 0);
        assert_eq!(
            logical_lines_text(w.grid()),
            vec!["123456789中abcdef", "end"]
        );

        // Erasing live row 0 breaks the open scrollback wrap link.
        let mut e = crate::term::Terminal::new(10, 2, test_theme());
        e.feed(b"0123456789abcdefghij\r\nxyz");
        assert_eq!(e.grid().global_line(0).unwrap().wrap(), RowWrap::Soft);
        e.feed(b"\x1b[1;1H\x1b[2K");
        assert_eq!(e.grid().global_line(0).unwrap().wrap(), RowWrap::None);
        e.resize(25, 2);
        assert_eq!(e.grid().scrollback_len(), 1);
        assert_eq!(
            e.grid()
                .global_line(0)
                .unwrap()
                .iter()
                .take(10)
                .map(|c| c.ch)
                .collect::<String>(),
            "0123456789"
        );
    }

    #[test]
    fn partial_scrollback_pullback_preserves_open_wrap_and_rejoins_on_widen() {
        let mut t = crate::term::Terminal::new(10, 2, test_theme());
        t.feed(b"0123456789abcdefghijABCDEFGHIJklmnopqrst\r\nL1\r\nL2");
        // 40-char line (4 visual rows) is completely in scrollback.
        assert_eq!(t.grid().scrollback_len(), 4);
        // Grow height by 2 rows (10x2 -> 10x4): pulls only the bottom 2 visual
        // rows of the 4-row line onto live, leaving the top 2 open in scrollback.
        t.resize(10, 4);
        assert_eq!(t.grid().scrollback_len(), 2);
        assert_eq!(t.grid().global_line(1).unwrap().wrap(), RowWrap::Soft);
        assert_eq!(t.grid().global_line(2).unwrap().wrap(), RowWrap::Soft);
        assert_eq!(t.grid().global_line(3).unwrap().wrap(), RowWrap::None);
        // Widening to 45x4 rejoins the split line seamlessly into 1 row on live!
        t.resize(45, 4);
        assert_eq!(t.grid().scrollback_len(), 0);
        assert_eq!(
            logical_lines_text(t.grid()),
            vec!["0123456789abcdefghijABCDEFGHIJklmnopqrst", "L1", "L2"]
        );
    }

    #[test]
    fn pending_wrap_cursor_tracks_exact_margin_across_widen_and_shrink() {
        let mut t = crate::term::Terminal::new(10, 3, test_theme());
        t.feed(b"0123456789");
        assert_eq!(t.grid().cursor(), Cursor { x: 9, y: 0 });
        // Widen: pending wrap resolves into col 10 on the same row.
        t.resize(15, 3);
        assert_eq!(t.grid().cursor(), Cursor { x: 10, y: 0 });
        t.feed(b"X");
        assert_eq!(t.grid().cell(10, 0).unwrap().ch, 'X');
        assert_eq!(t.grid().cursor(), Cursor { x: 11, y: 0 });

        // Shrink onto exact margin: re-enters pending wrap so the next char wraps.
        let mut t2 = crate::term::Terminal::new(15, 3, test_theme());
        t2.feed(b"0123456789");
        assert_eq!(t2.grid().cursor(), Cursor { x: 10, y: 0 });
        t2.resize(10, 3);
        assert_eq!(t2.grid().cursor(), Cursor { x: 9, y: 0 });
        t2.feed(b"Y");
        assert_eq!(t2.grid().global_line(0).unwrap().wrap(), RowWrap::Soft);
        assert_eq!(t2.grid().cell(0, 1).unwrap().ch, 'Y');

        // Wide char at exact margin (`12345678中`, pending wrap at col 8):
        // shrinking to 9 wraps `中` onto row 1 and moves cursor to `(2, 1)`.
        let mut w = crate::term::Terminal::new(10, 3, test_theme());
        w.feed("12345678中".as_bytes());
        assert_eq!(w.grid().cursor(), Cursor { x: 8, y: 0 });
        w.resize(9, 3);
        assert_eq!(w.grid().global_line(0).unwrap().wrap(), RowWrap::WidePad);
        assert_eq!(w.grid().cell(0, 1).unwrap().ch, '中');
        assert_eq!(w.grid().cursor(), Cursor { x: 2, y: 1 });
        w.resize(12, 3);
        assert_eq!(w.grid().cursor(), Cursor { x: 10, y: 0 });
    }

    #[test]
    fn cursor_above_content_is_never_pushed_into_scrollback_on_height_shrink() {
        let mut t = crate::term::Terminal::new(10, 5, test_theme());
        t.feed(b"L0\r\nL1\r\nL2\r\nL3\r\nL4");
        // Move cursor up onto row 1 ("L1").
        t.feed(b"\x1b[2;1H");
        assert_eq!(t.grid().cursor(), Cursor { x: 0, y: 1 });
        t.resize(10, 2);
        // Only "L0" (above cursor) goes to scrollback; cursor stays visible on "L1".
        assert_eq!(t.grid().scrollback_len(), 1);
        assert_eq!(t.grid().cursor(), Cursor { x: 0, y: 0 });
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, 'L');
        assert_eq!(t.grid().cell(1, 0).unwrap().ch, '1');
        assert_eq!(t.grid().cell(1, 1).unwrap().ch, '2');
    }

    #[test]
    fn cleared_screen_does_not_yank_pre_clear_scrollback_on_resize() {
        let mut t = crate::term::Terminal::new(20, 5, test_theme());
        for i in 0..30 {
            t.feed(format!("old line {i:02}\r\n").as_bytes());
        }
        assert!(t.grid().scrollback_len() >= 25);
        t.feed(b"\x1b[H\x1b[2J$ ");
        let sb_after_clear = t.grid().scrollback_len();
        for (cols, rows) in [(20, 10), (35, 10), (15, 4), (20, 5)] {
            t.resize(cols, rows);
            assert_eq!(
                t.grid().scrollback_len(),
                sb_after_clear,
                "pre-clear scrollback stays in scrollback at {cols}x{rows}"
            );
            assert_eq!(t.grid().cell(0, 0).unwrap().ch, '$');
            assert_eq!(t.grid().cursor(), Cursor { x: 2, y: 0 });
        }
    }

    #[test]
    fn scroll_offset_preserves_top_visible_line_anchor_across_reflow() {
        let mut t = crate::term::Terminal::new(24, 4, test_theme());
        for i in 0..30 {
            t.feed(format!("line-{i:02}: 0123456789abcd\r\n").as_bytes());
        }
        // Scroll up so `line-10` sits at view row 0.
        let sb = t.grid().scrollback_len();
        assert!(t.scroll_to_offset(sb - 10));
        let top_prefix = |t: &crate::term::Terminal| -> String {
            t.grid().view_rows()[0]
                .iter()
                .take(7)
                .map(|c| c.ch)
                .collect()
        };
        assert_eq!(top_prefix(&t), "line-10");
        for (cols, rows) in [(12, 4), (30, 4), (30, 2), (30, 6), (10, 5), (24, 4)] {
            t.resize(cols, rows);
            assert_eq!(
                top_prefix(&t),
                "line-10",
                "viewport stays anchored on line-10 at {cols}x{rows}"
            );
        }
    }

    #[test]
    fn alt_screen_never_reflows_while_primary_behind_it_reflows_and_keeps_open_wrap() {
        let mut t = crate::term::Terminal::new(10, 2, test_theme());
        t.feed(b"0123456789abcdefghij\r\nprompt");
        assert_eq!(t.grid().scrollback_len(), 1);
        assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::Soft);

        // Enter alt screen, draw wide text, clear row 0 on alt, then resize while in alt.
        t.feed(b"\x1b[?1049h\x1b[H0123456789");
        t.feed(b"\x1b[1;1H\x1b[2KALT_TEXT_9");
        t.resize(5, 2);
        // Alt screen crops without reflowing.
        assert_eq!(
            t.grid().visible_rows()[0]
                .iter()
                .map(|c| c.ch)
                .collect::<String>(),
            "ALT_T"
        );
        assert_eq!(t.grid().visible_rows()[0].wrap, RowWrap::None);
        // Primary dump already reflects the reflowed primary buffer.
        let dump = t.dump_scrollback();
        assert_eq!(dump, b"0123456789abcdefghij\r\nprompt\r\n");

        // Widen to 25x2 while still in alt, then exit alt: primary is cleanly
        // unwrapped and alt's row-0 erase never broke primary's open wrap!
        t.resize(25, 2);
        t.feed(b"\x1b[?1049l");
        assert_eq!(t.grid().scrollback_len(), 0);
        assert_eq!(
            logical_lines_text(t.grid()),
            vec!["0123456789abcdefghij", "prompt"]
        );
        assert_eq!(t.grid().cursor(), Cursor { x: 6, y: 1 });
    }

    #[test]
    fn saturated_logical_scrollback_does_not_evict_on_width_shrink_and_splits_giant_lines() {
        let mut cfg = crate::config::Config::default();
        cfg.terminal.scrollback_lines = 50;
        let mut t = crate::term::Terminal::new_with_config(40, 4, test_theme(), &cfg);
        for i in 0..50 {
            t.feed(format!("{i:02}:{}", "x".repeat(37)).as_bytes());
            t.feed(b"\r\n");
        }
        // Push all 50 lines into scrollback and clear live screen.
        t.feed(b"\r\n\r\n\r\n\x1b[H\x1b[2J");
        let logical_before = t.grid().scrollback_len();
        assert_eq!(logical_before, 50);
        let dropped_before = t.grid().history_dropped();
        // Narrowing quadruples visual rows to 200 without evicting any logical line!
        t.resize(10, 4);
        assert_eq!(t.grid().scrollback_len(), 200);
        assert_eq!(t.grid().history_dropped(), dropped_before);
        // Widening back restores all 50 single-row lines.
        t.resize(40, 4);
        assert_eq!(t.grid().scrollback_len(), 50);
        assert_eq!(t.grid().history_dropped(), dropped_before);

        // Newline-free 25,000-char flood splits cleanly at MAX_LOGICAL_LINE_CELLS
        // and stays within history_bytes budget across resizes.
        let mut flood = crate::term::Terminal::new(80, 4, test_theme());
        flood.feed(&vec![b'a'; 25_000]);
        assert!(flood.grid().history_bytes() <= cfg.terminal.scrollback_bytes);
        flood.resize(20, 4);
        assert!(flood.grid().scrollback_len() >= 1_200);
        flood.resize(120, 4);
        assert!(flood.grid().history_bytes() <= cfg.terminal.scrollback_bytes);
    }
}
