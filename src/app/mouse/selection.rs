//! Local click/drag selection: word/line bounds, click chains, drag extension.

use std::time::Instant;

use crate::app::App;
use crate::selection::{CellPos, Selection};

/// Multi-click chain: last grid press time, view cell, and count
/// (1 single, 2 word, 3 line, 4 command output). The 3rd and 4th presses match
/// anywhere on the same view row; the 2nd needs the exact cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ClickState {
    pub time: Instant,
    pub pos: (usize, usize),
    pub count: u8,
}

/// Next click count for a press at `pos`/`now`. Pure for headless testing:
/// outside the threshold or after a quadruple-click the chain restarts at 1.
pub(super) fn next_click_count(
    now: Instant,
    last: Option<ClickState>,
    pos: (usize, usize),
    threshold_ms: u64,
) -> u8 {
    let Some(last) = last else {
        return 1;
    };
    if now.duration_since(last.time).as_millis() > u128::from(threshold_ms) {
        return 1;
    }
    if last.count >= 4 {
        return 1;
    }
    if last.count == 2 || last.count == 3 {
        // Triple/quadruple-click: same view row is enough.
        if last.pos.1 == pos.1 {
            return last.count + 1;
        }
        return 1;
    }
    if last.pos == pos {
        return 2;
    }
    1
}

/// `SelCell` snapshot of one global line for word/line math.
pub(super) fn sel_cells_for_global(
    grid: &crate::grid::Grid,
    global: usize,
) -> Vec<crate::selection::SelCell> {
    grid.global_line_cells(global)
        .map(|row| {
            row.into_iter()
                .map(|c| crate::selection::SelCell {
                    text: c.cluster(),
                    width: c.width,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Word bounds at (`col`, `global`), clamped to the grid width.
pub(super) fn word_bounds_at(
    grid: &crate::grid::Grid,
    col: usize,
    global: usize,
    config: &crate::config::SelectionConfig,
) -> (usize, usize) {
    let cols = grid.cols();
    if cols == 0 {
        return (0, 0);
    }
    let row = sel_cells_for_global(grid, global);
    if row.is_empty() {
        return (
            col.min(cols.saturating_sub(1)),
            col.min(cols.saturating_sub(1)),
        );
    }
    let (mut sx, mut ex) = crate::selection::expand_word(&row, col, config);
    sx = sx.min(cols.saturating_sub(1));
    ex = ex.min(cols.saturating_sub(1));
    (sx, ex)
}

/// Trimmed line end (inclusive) at `global`, clamped to the grid width.
pub(super) fn line_end_at(grid: &crate::grid::Grid, global: usize) -> usize {
    let cols = grid.cols();
    if cols == 0 {
        return 0;
    }
    let row = sel_cells_for_global(grid, global);
    if row.is_empty() {
        return cols.saturating_sub(1);
    }
    crate::selection::expand_line(&row)
        .1
        .min(cols.saturating_sub(1))
}

/// Selection endpoints `(anchor, active)` while dragging to (`col`, `global`)
/// from `anchor`: chars follow the cursor, words span whole matches, lines
/// span whole rows. The anchor stays at the pressed end so direction survives.
pub(super) fn drag_selection(
    grid: &crate::grid::Grid,
    mode: crate::selection::SelectMode,
    anchor: CellPos,
    col: usize,
    g: usize,
    config: &crate::config::SelectionConfig,
) -> (CellPos, CellPos) {
    match mode {
        crate::selection::SelectMode::Char => (
            CellPos {
                x: anchor.x,
                y: anchor.y,
            },
            CellPos { x: col, y: g },
        ),
        crate::selection::SelectMode::Word => {
            let (asx, aex) = word_bounds_at(grid, anchor.x, anchor.y, config);
            let (csx, cex) = word_bounds_at(grid, col, g, config);
            // Same global line: span both words on that line.
            if anchor.y == g {
                let s = asx.min(csx);
                let e = aex.max(cex);
                // Direction follows the drag so further motion is stable.
                if (g, col) < (anchor.y, anchor.x) {
                    (CellPos { x: e, y: g }, CellPos { x: s, y: g })
                } else {
                    (CellPos { x: s, y: g }, CellPos { x: e, y: g })
                }
            } else if g > anchor.y {
                (
                    CellPos {
                        x: asx,
                        y: anchor.y,
                    },
                    CellPos { x: cex, y: g },
                )
            } else {
                (
                    CellPos {
                        x: aex,
                        y: anchor.y,
                    },
                    CellPos { x: csx, y: g },
                )
            }
        }
        crate::selection::SelectMode::Line => {
            let (lo, hi) = (anchor.y.min(g), anchor.y.max(g));
            let end = line_end_at(grid, hi);
            // Anchor stays at the pressed end so direction survives.
            if g < anchor.y {
                (
                    CellPos {
                        x: end,
                        y: anchor.y,
                    },
                    CellPos { x: 0, y: lo },
                )
            } else {
                (CellPos { x: 0, y: lo }, CellPos { x: end, y: hi })
            }
        }
    }
}

impl App {
    pub(super) fn row_sel_cells(
        &self,
        view_row: usize,
    ) -> Option<(Vec<crate::selection::SelCell>, usize)> {
        let tab = self.active_tab()?;
        let row_cells = tab
            .terminal
            .grid()
            .view_rows()
            .get(view_row)
            .map(|r| {
                r.iter()
                    .map(|c| crate::selection::SelCell {
                        text: c.cluster(),
                        width: c.width,
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some((row_cells, tab.terminal.cols()))
    }

    pub(super) fn apply_click_selection(
        &mut self,
        selection: Selection,
        mode: crate::selection::SelectMode,
        anchor: CellPos,
    ) {
        if let Some(tab) = self.active_tab_mut() {
            tab.selection = Some(selection);
            tab.selecting = true;
            tab.select_mode = mode;
            tab.select_anchor = Some(anchor);
        }
        self.request_redraw();
    }

    pub(super) fn handle_local_selection_press(&mut self, cell: Option<(usize, usize)>) {
        let now = Instant::now();
        let Some((col, view_row)) = cell else {
            return;
        };
        let Some(global) = self.view_to_global(view_row) else {
            return;
        };
        let count = next_click_count(
            now,
            self.last_click,
            (col, view_row),
            self.config.selection.double_click_ms,
        );
        self.last_click = Some(ClickState {
            time: now,
            pos: (col, view_row),
            count,
        });
        let anchor = CellPos { x: col, y: global };
        match count {
            2 | 3 => {
                // Double-click: word on this visual row; hold-and-drag
                // extends by words (`select_mode` drives the motion).
                // Triple-click: whole visual line (trimmed); drag
                // extends by lines.
                let Some((row_cells, cols)) = self.row_sel_cells(view_row) else {
                    return;
                };
                let ((sx, ex), mode) = if count == 2 {
                    (
                        crate::selection::expand_word(&row_cells, col, &self.config.selection),
                        crate::selection::SelectMode::Word,
                    )
                } else {
                    (
                        crate::selection::expand_line(&row_cells),
                        crate::selection::SelectMode::Line,
                    )
                };
                // Clamp to visible cols so a resized row can't overflow.
                let max_col = cols.saturating_sub(1);
                self.apply_click_selection(
                    Selection {
                        anchor: CellPos {
                            x: sx.min(max_col),
                            y: global,
                        },
                        active: CellPos {
                            x: ex.min(max_col),
                            y: global,
                        },
                    },
                    mode,
                    anchor,
                );
                return;
            }
            4 => {
                // Quadruple-click: select the enclosing OSC 133 command
                // output block; falls back cleanly to a fresh single
                // click when no marked command covers this row.
                if self.select_command_output_at_global(global) {
                    return;
                }
                self.last_click = Some(ClickState {
                    time: now,
                    pos: (col, view_row),
                    count: 1,
                });
            }
            _ => {}
        }
        self.apply_click_selection(
            Selection::new(anchor),
            crate::selection::SelectMode::Char,
            anchor,
        );
    }

    pub(super) fn handle_local_selection_release(&mut self) {
        let selecting = self.active_tab().is_some_and(|t| t.selecting);
        if !selecting {
            return;
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.selecting = false;
            tab.select_anchor = None;
            tab.select_mode = crate::selection::SelectMode::Char;
            if tab.selection.as_ref().is_some_and(|s| s.is_empty()) {
                tab.selection = None;
            }
        }
        self.request_redraw();
    }
}
