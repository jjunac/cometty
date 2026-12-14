mod alt;
mod cell;
mod dump;
mod edit;
mod history;
mod link;
mod reflow;
mod resize;
mod row;
mod scroll;
mod style;
#[cfg(test)]
mod tests;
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
    /// Primary-screen state parked while the alternate screen is active.
    saved_main: Option<alt::SavedMainScreen>,
    cursor_enabled: bool,
    bracketed_paste: bool,
    cursor_app: bool,
    keypad_app: bool,
    scroll_offset: usize,
    cursor_style: CursorStyle,
    saved_style: Option<CursorStyle>,
    scroll_top: usize,
    scroll_bottom: usize,
    origin_mode: bool,
    insert_mode: bool,
    auto_wrap: bool,
    saved_origin: Option<bool>,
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
            saved_main: None,
            cursor_enabled: true,
            bracketed_paste: false,
            cursor_app: false,
            keypad_app: false,
            scroll_offset: 0,
            cursor_style: cursor_style_from_config(config),
            saved_style: None,
            scroll_top: 0,
            scroll_bottom: rows.saturating_sub(1),
            origin_mode: false,
            insert_mode: false,
            auto_wrap: true,
            saved_origin: None,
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
