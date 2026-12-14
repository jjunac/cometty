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
                crate::links::detected_link_at_in_grid_with_probe(t.grid(), line, col, &ctx, |_| {
                    false
                }) == Some(crate::links::LinkTarget::Url(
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
