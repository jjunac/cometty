use vte::Params;

use super::{CwdHost, Terminal};
use crate::grid::{CursorShape, CursorStyle};

impl Terminal {
    fn param_at(params: &Params, idx: usize, default: u16) -> u16 {
        match Self::params_iter(params).nth(idx) {
            Some(0) | None => default,
            Some(value) => value,
        }
    }

    fn params_iter(params: &Params) -> impl Iterator<Item = u16> + '_ {
        params.iter().flat_map(|p| p.iter().copied())
    }

    fn params_is_empty(params: &Params) -> bool {
        Self::params_iter(params).next().is_none()
    }

    fn set_private_mode(&mut self, mode: u16, set: bool) {
        match mode {
            1 => self.grid.set_cursor_app_mode(set),
            4 => self.grid.set_insert_mode(set),
            6 => self.grid.set_origin_mode(set),
            7 => {
                self.grid.set_auto_wrap(set);
                if !set {
                    self.pending_wrap = false;
                }
            }
            25 => self.grid.set_cursor_enabled(set),
            66 => self.grid.set_keypad_app_mode(set),
            1000 => self.grid.set_mouse_press(set),
            1002 => self.grid.set_mouse_drag(set),
            1003 => self.grid.set_mouse_any(set),
            1004 => self.grid.set_focus_report(set),
            1006 => self.grid.set_mouse_sgr(set),
            2004 => self.grid.set_bracketed_paste(set),
            2026 => {
                if set {
                    self.grid.sync_begin();
                } else {
                    self.grid.sync_end();
                }
            }
            47 | 1047 | 1049 => {
                if set {
                    if mode == 1049 {
                        self.grid.save_cursor();
                    }
                    self.grid.enter_alt(mode == 1049);
                } else {
                    self.grid.exit_alt();
                    if mode == 1049 {
                        self.grid.restore_cursor();
                    }
                    if self.prompts_need_remap {
                        self.prompts.remap_after_reflow(&self.grid);
                        self.prompts_need_remap = false;
                    }
                }
                self.pending_wrap = false;
            }
            1048 => {
                if set {
                    self.grid.save_cursor();
                } else {
                    self.grid.restore_cursor();
                }
            }
            _ => {}
        }
    }

    fn set_cursor_style(&mut self, ps: u16) {
        let style = match ps {
            0 | 1 => CursorStyle {
                shape: CursorShape::Block,
                blinking: true,
            },
            2 => CursorStyle {
                shape: CursorShape::Block,
                blinking: false,
            },
            3 => CursorStyle {
                shape: CursorShape::Underline,
                blinking: true,
            },
            4 => CursorStyle {
                shape: CursorShape::Underline,
                blinking: false,
            },
            5 => CursorStyle {
                shape: CursorShape::Bar,
                blinking: true,
            },
            6 => CursorStyle {
                shape: CursorShape::Bar,
                blinking: false,
            },
            _ => return,
        };
        self.grid.set_cursor_style(style);
    }
}

impl Terminal {
    pub(super) fn print_scalar(&mut self, c: char) {
        // DECAWM off: no pending wrap; Grid clamps to the last column.
        if !self.grid.auto_wrap() {
            self.pending_wrap = false;
        }
        // Pending wrap clamps the cursor onto the last cell: a combining /
        // ZWJ continuation must attach there, not wrap and not attach one
        // cell back. Preserve pending state for the next advancing char.
        if self.pending_wrap {
            let cur = self.grid.cursor();
            if self.grid.append_to_cell(cur.x, cur.y, c) {
                return;
            }
            self.grid.wrap_newline(false);
            self.pending_wrap = false;
            // Fall through to write `c` fresh (it wasn't a continuation of
            // the margin cell). Combining at a fresh line start attaches via
            // the normal path below if applicable.
        }
        // Combining / ZWJ / flag continuations attach to the previous
        // cluster without wrapping or moving the cursor.
        if self.grid.append_to_prev(c) {
            return;
        }
        if c != '\0' && !crate::grid::unicode::is_joining_modifier(c) {
            self.last_graphic = Some(c);
        }
        if !self.pending_wrap {
            // Pending case already newlined above; otherwise resolve an
            // overfull cursor (e.g. after a direct grid write).
            self.grid.handle_wrap_if_needed();
        }
        // After newline, cursor.x is 0.
        self.grid.put_fresh_char(c);
        if self.grid.auto_wrap() && self.grid.cursor().x >= self.grid.cols() {
            self.pending_wrap = true;
            // Clamp visual cursor to last column until wrap resolves.
            let y = self.grid.cursor().y;
            self.grid.set_cursor(self.grid.cols().saturating_sub(1), y);
            // put_char already advanced x to cols; set_cursor above fixes it.
            // Re-advance pending state: next print will newline.
            // But set_cursor cleared the >=cols condition; keep pending_wrap.
            // Note: set_cursor snaps off continuations, so a wide lead at
            // the margin keeps the visual cursor on its lead cell.
        } else if !self.grid.auto_wrap() {
            self.pending_wrap = false;
        }
    }
}

impl vte::Perform for Terminal {
    fn print(&mut self, c: char) {
        if !self.pending_wrap && matches!(c, ' '..='~') && self.grid.try_put_ascii(c) {
            self.last_graphic = Some(c);
        } else {
            self.print_scalar(c);
        }
    }

    fn execute(&mut self, byte: u8) {
        self.pending_wrap = false;
        match byte {
            b'\n' | 0x0B | 0x0C => self.grid.newline(),
            b'\r' => self.grid.carriage_return(),
            0x08 => self.grid.backspace(),
            b'\t' => self.grid.tab(),
            // Bell: no sound; an unseen tab glows (see `take_attention`).
            // A BEL that terminates an OSC never reaches `execute`.
            0x07 => self.pending_attention = true,
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        if !intermediates.is_empty() {
            match (intermediates, action) {
                (b"?", 'h' | 'l') => {
                    let set = action == 'h';
                    self.pending_wrap = false;
                    for mode in Self::params_iter(params) {
                        self.set_private_mode(mode, set);
                    }
                }
                (b" ", 'q') => {
                    // DECSCUSR: `CSI Ps SP q` cursor shape + blink.
                    self.pending_wrap = false;
                    self.set_cursor_style(Self::param_at(params, 0, 0));
                }
                (b"?", 'n') => {
                    // DECXCPR: `CSI ? 6 n` extended cursor position report.
                    self.pending_wrap = false;
                    if Self::params_iter(params).next().unwrap_or(0) == 6 {
                        let (row, col) = self.cpr_position();
                        let reply = format!("\x1b[?{row};{col}R");
                        self.push_response(reply.as_bytes());
                    }
                }
                (b"$", 'p') => {
                    // DECRQM (ANSI): `CSI Ps $ p`.
                    self.pending_wrap = false;
                    let mode = Self::params_iter(params).next().unwrap_or(0);
                    let val = self.grid.query_ansi_mode(mode);
                    let reply = format!("\x1b[{mode};{val}$y");
                    self.push_response(reply.as_bytes());
                }
                (b"?$", 'p') => {
                    // DECRQM (private): `CSI ? Ps $ p`.
                    self.pending_wrap = false;
                    let mode = Self::params_iter(params).next().unwrap_or(0);
                    let val = self.grid.query_private_mode(mode);
                    let reply = format!("\x1b[?{mode};{val}$y");
                    self.push_response(reply.as_bytes());
                }
                (b">", 'c') => {
                    // Secondary DA: report a minimal xterm-like identity.
                    self.pending_wrap = false;
                    self.push_response(b"\x1b[>0;95;0c");
                }
                _ => {}
            }
            return;
        }
        self.pending_wrap = false;
        match action {
            'h' | 'l' => {
                // SM / RM without `?`: only IRM (4) is supported.
                let set = action == 'h';
                for mode in Self::params_iter(params) {
                    if mode == 4 {
                        self.grid.set_insert_mode(set);
                    }
                }
            }
            'r' => {
                // DECSTBM: `CSI top;bottom r` (1-based). Empty = full reset.
                if Self::params_is_empty(params) {
                    self.grid.reset_scroll_region();
                    self.grid.home_cursor();
                } else {
                    let rows = self.grid.rows();
                    let top = Self::param_at(params, 0, 1);
                    let bottom = Self::param_at(params, 1, rows.max(1) as u16);
                    let top0 = top.saturating_sub(1) as usize;
                    let bottom0 = bottom.saturating_sub(1) as usize;
                    // Invalid (`top >= bottom`) is ignored.
                    self.grid.set_scroll_region(top0, bottom0);
                }
            }
            'A' => {
                let n = Self::param_at(params, 0, 1) as isize;
                self.grid.move_cursor(0, -n);
            }
            'B' | 'e' => {
                let n = Self::param_at(params, 0, 1) as isize;
                self.grid.move_cursor(0, n);
            }
            'C' | 'a' => {
                let n = Self::param_at(params, 0, 1) as isize;
                self.grid.move_cursor(n, 0);
            }
            'D' => {
                let n = Self::param_at(params, 0, 1) as isize;
                self.grid.move_cursor(-n, 0);
            }
            'E' => {
                let n = Self::param_at(params, 0, 1) as isize;
                let y = self.grid.cursor().y as isize + n;
                let y = y.clamp(0, self.grid.rows().saturating_sub(1) as isize) as usize;
                self.grid.set_cursor(0, y);
            }
            'F' => {
                let n = Self::param_at(params, 0, 1) as isize;
                let y = self.grid.cursor().y as isize - n;
                let y = y.clamp(0, self.grid.rows().saturating_sub(1) as isize) as usize;
                self.grid.set_cursor(0, y);
            }
            'G' | '`' => {
                let col = Self::param_at(params, 0, 1).saturating_sub(1) as usize;
                let y = self.grid.cursor().y;
                self.grid.set_cursor(col, y);
            }
            'd' => {
                let mut row = Self::param_at(params, 0, 1).saturating_sub(1) as usize;
                if self.grid.origin_mode() {
                    row = row.saturating_add(self.grid.scroll_region().0);
                }
                let x = self.grid.cursor().x;
                self.grid.set_cursor(x, row);
            }
            'H' | 'f' => {
                let mut row = Self::param_at(params, 0, 1).saturating_sub(1) as usize;
                let col = Self::param_at(params, 1, 1).saturating_sub(1) as usize;
                if self.grid.origin_mode() {
                    row = row.saturating_add(self.grid.scroll_region().0);
                }
                self.grid.set_cursor(col, row);
            }
            'J' => {
                let mode = Self::param_at(params, 0, 0);
                self.grid.erase_in_display(mode);
                if !self.grid.is_alt() && (mode == 2 || mode == 3) {
                    let live_base = self.grid.history_dropped() + self.grid.scrollback_len() as u64;
                    self.prompts.clear_from(live_base);
                    if mode == 3 {
                        self.prompts.prune(self.grid.history_dropped());
                    }
                }
            }
            'K' => {
                let mode = Self::param_at(params, 0, 0);
                self.grid.erase_in_line(mode);
            }
            'm' => {
                self.grid.sgr_params(params);
            }
            's' => self.grid.save_cursor(),
            'u' => self.grid.restore_cursor(),
            '@' => {
                // ICH: insert blanks at the cursor, shifting the row right.
                let n = Self::param_at(params, 0, 1) as usize;
                self.grid.insert_chars(n);
            }
            'P' => {
                // DCH: delete chars at the cursor, shifting the row left.
                let n = Self::param_at(params, 0, 1) as usize;
                self.grid.delete_chars(n);
            }
            'X' => {
                // ECH: erase chars at the cursor without shifting.
                let n = Self::param_at(params, 0, 1) as usize;
                self.grid.erase_chars(n);
            }
            'b' => {
                // REP: repeat the last graphic character.
                let n = Self::param_at(params, 0, 1) as usize;
                let n = n.clamp(1, 16384);
                if let Some(c) = self.last_graphic {
                    // Route through `print` so wrap / wide / insert-mode
                    // handling matches a normally typed character.
                    // `last_graphic` stays `c`, so chained REPs repeat it.
                    for _ in 0..n {
                        self.print(c);
                    }
                    // `print` may leave a pending wrap behind; keep it so
                    // a following char wraps exactly like typed output.
                }
            }
            'c' => {
                // Primary DA: VT100 with advanced video (`?1;2`).
                self.push_response(b"\x1b[?1;2c");
            }
            'n' => {
                let ps = Self::params_iter(params).next().unwrap_or(0);
                match ps {
                    5 => self.push_response(b"\x1b[0n"),
                    6 => {
                        let (row, col) = self.cpr_position();
                        let reply = format!("\x1b[{row};{col}R");
                        self.push_response(reply.as_bytes());
                    }
                    _ => {}
                }
            }
            'L' => {
                let n = Self::param_at(params, 0, 1) as usize;
                self.invalidate_primary_line_edit_marks();
                self.grid.insert_lines(n);
            }
            'M' => {
                let n = Self::param_at(params, 0, 1) as usize;
                self.invalidate_primary_line_edit_marks();
                self.grid.delete_lines(n);
            }
            'S' => {
                let n = Self::param_at(params, 0, 1) as usize;
                if !self.grid.is_alt() && !self.grid.is_full_region() {
                    self.invalidate_primary_region_marks();
                }
                self.grid.scroll_up(n);
            }
            'T' => {
                let n = Self::param_at(params, 0, 1) as usize;
                if !self.grid.is_alt() {
                    self.invalidate_primary_region_marks();
                }
                self.grid.scroll_down(n);
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], _ignore: bool, byte: u8) {
        self.pending_wrap = false;
        if intermediates.is_empty() {
            match byte {
                b'M' => {
                    if !self.grid.is_alt() && self.grid.rows() > 0 {
                        let (top, bottom) = self.grid.scroll_region();
                        let max = self.grid.rows() - 1;
                        let top = top.min(max);
                        let bottom = bottom.min(max);
                        if self.grid.cursor().y == top && top < bottom {
                            self.invalidate_primary_region_marks();
                        }
                    }
                    self.grid.reverse_index();
                }
                b'7' => self.grid.save_cursor(),
                b'8' => self.grid.restore_cursor(),
                b'=' => self.grid.set_keypad_app_mode(true),
                b'>' => self.grid.set_keypad_app_mode(false),
                b'c' => {
                    // Full reset: back to main buffer with default modes.
                    self.grid.exit_alt();
                    self.grid.set_cursor_enabled(true);
                    self.grid.set_bracketed_paste(false);
                    self.grid.set_cursor_app_mode(false);
                    self.grid.set_keypad_app_mode(false);
                    self.grid.reset_mouse_and_focus();
                    self.grid.set_cursor_style(CursorStyle::default());
                    self.grid.reset_margins_and_modes();
                    // Reset pen before clearing so BCE erase uses default bg.
                    self.grid.sgr(&[0]);
                    self.grid.set_hyperlink(None);
                    self.grid.clear_all();
                    self.grid.set_cursor(0, 0);
                    self.title.clear();
                    self.title_version += 1;
                    self.cwd = None;
                    self.cwd_host = CwdHost::Empty;
                    self.status.clear();
                    self.prompts.clear();
                    self.prompts_need_remap = false;
                    self.last_graphic = None;
                }
                _ => {}
            }
        }
    }

    fn hook(&mut self, _params: &Params, _intermediates: &[u8], _ignore: bool, _action: char) {}

    fn osc_dispatch(&mut self, params: &[&[u8]], bell_terminated: bool) {
        self.dispatch_osc(params, bell_terminated);
    }
}

impl Terminal {
    /// Drop primary-screen prompt marks in the live rows rotated by `IL` / `DL`.
    fn invalidate_primary_line_edit_marks(&mut self) {
        if self.grid.is_alt() || self.grid.rows() == 0 {
            return;
        }
        let max = self.grid.rows() - 1;
        let (top, bottom) = self.grid.scroll_region();
        let top = top.min(max);
        let bottom = bottom.min(max);
        let y = self.grid.cursor().y.min(max);
        if y < top || y > bottom {
            return;
        }
        let live_base = self.grid.history_dropped() + self.grid.scrollback_len() as u64;
        self.prompts
            .clear_range(live_base + y as u64, live_base + bottom as u64);
    }

    /// Drop primary-screen prompt marks inside the active scroll margins.
    fn invalidate_primary_region_marks(&mut self) {
        if self.grid.is_alt() || self.grid.rows() == 0 {
            return;
        }
        let max = self.grid.rows() - 1;
        let (top, bottom) = self.grid.scroll_region();
        let top = top.min(max);
        let bottom = bottom.min(max);
        if top > bottom {
            return;
        }
        let live_base = self.grid.history_dropped() + self.grid.scrollback_len() as u64;
        self.prompts
            .clear_range(live_base + top as u64, live_base + bottom as u64);
    }
}

#[cfg(test)]
mod tests {
    use crate::term::tests::{feed_str, test_terminal};

    #[test]
    fn alt_screen_1049_swaps_and_restores() {
        let mut t = test_terminal(5, 3);
        feed_str(&mut t, "hi");
        feed_str(&mut t, "\x1b[?1049h");
        assert!(t.is_alt());
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, ' ');
        feed_str(&mut t, "X");
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, 'X');
        assert_eq!(t.grid().scrollback_len(), 0);
        feed_str(&mut t, "\x1b[?1049l");
        assert!(!t.is_alt());
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, 'h');
        assert_eq!(t.grid().cell(1, 0).unwrap().ch, 'i');
    }

    #[test]
    fn alt_screen_1047_and_cursor_save_restore() {
        let mut t = test_terminal(5, 3);
        feed_str(&mut t, "ab");
        feed_str(&mut t, "\x1b[?1048h\x1b[?1047h");
        assert!(t.is_alt());
        feed_str(&mut t, "\x1b[?1047l\x1b[?1048l");
        assert!(!t.is_alt());
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, 'a');
    }

    #[test]
    fn alternate_screen_resize_remaps_primary_prompt_marks_on_exit() {
        let setup = "\x1b]133;A\x07$ \r\n\x1b]133;C\x070123456789\x1b]133;D;0\x07";
        let mut reference = test_terminal(10, 4);
        feed_str(&mut reference, setup);
        reference.resize(5, 4);
        let expected = reference.target_command_output().expect("output range");
        assert_ne!(expected.start.y, expected.end.y);

        for mode in [47, 1047, 1049] {
            let mut t = test_terminal(10, 4);
            feed_str(&mut t, setup);
            feed_str(&mut t, &format!("\x1b[?{mode}h"));
            t.resize(5, 4);
            assert!(t.prompts_need_remap);
            feed_str(&mut t, &format!("\x1b[?{mode}l"));
            assert!(!t.prompts_need_remap, "mode {mode}");
            assert_eq!(t.target_command_output(), Some(expected), "mode {mode}");
            if mode == 1049 {
                assert_eq!(t.grid().cursor(), reference.grid().cursor(), "mode {mode}");
            }
        }
    }

    #[test]
    fn csi_intermediates_preserve_pending_wrap_only_when_unrecognized() {
        let mut ignored = test_terminal(3, 2);
        feed_str(&mut ignored, "abc\x1b[>z");
        assert!(ignored.pending_wrap);
        feed_str(&mut ignored, "X");
        assert_eq!(ignored.grid().cell(0, 1).unwrap().ch, 'X');

        let mut recognized = test_terminal(3, 2);
        feed_str(&mut recognized, "abc\x1b[>c");
        assert!(!recognized.pending_wrap);
        assert_eq!(recognized.take_response(), b"\x1b[>0;95;0c");
        feed_str(&mut recognized, "X");
        assert_eq!(recognized.grid().cell(2, 0).unwrap().ch, 'X');
    }

    #[test]
    fn decset_cursor_and_bracketed_modes() {
        let mut t = test_terminal(5, 3);
        assert!(t.cursor_visible());
        assert!(!t.bracketed_paste());
        feed_str(&mut t, "\x1b[?25l");
        assert!(!t.cursor_visible());
        feed_str(&mut t, "\x1b[?25h");
        assert!(t.cursor_visible());
        feed_str(&mut t, "\x1b[?2004h");
        assert!(t.bracketed_paste());
        feed_str(&mut t, "\x1b[?2004l");
        assert!(!t.bracketed_paste());
    }

    #[test]
    fn decckm_and_keypad_app_modes() {
        let mut t = test_terminal(5, 3);
        assert!(!t.cursor_app_mode());
        assert!(!t.keypad_app_mode());
        feed_str(&mut t, "\x1b[?1h");
        assert!(t.cursor_app_mode());
        feed_str(&mut t, "\x1b[?1l");
        assert!(!t.cursor_app_mode());
        feed_str(&mut t, "\x1b[?66h");
        assert!(t.keypad_app_mode());
        feed_str(&mut t, "\x1b[?66l");
        assert!(!t.keypad_app_mode());
        // DECKPAM / DECKPNM legacy sequences.
        feed_str(&mut t, "\x1b=");
        assert!(t.keypad_app_mode());
        feed_str(&mut t, "\x1b>");
        assert!(!t.keypad_app_mode());
        // Full reset clears both.
        feed_str(&mut t, "\x1b[?1h\x1b=\x1bc");
        assert!(!t.cursor_app_mode());
        assert!(!t.keypad_app_mode());
    }

    #[test]
    fn unknown_private_mode_ignored() {
        let mut t = test_terminal(5, 3);
        feed_str(&mut t, "ok\x1b[?9999h");
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, 'o');
        assert!(!t.is_alt());
    }

    #[test]
    fn cnl_and_cpl_move_to_column_zero() {
        let mut t = test_terminal(5, 4);
        feed_str(&mut t, "\x1b[3;3H"); // row 3, col 3 (1-based)
        feed_str(&mut t, "\x1b[1E");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (0, 3));
        feed_str(&mut t, "\x1b[2F");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (0, 1));
        // Clamped at the margins, never panics.
        feed_str(&mut t, "\x1b[99F");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (0, 0));
        feed_str(&mut t, "\x1b[99E");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (0, 3));
    }

    #[test]
    fn csi_params_index_without_alloc() {
        // Empty, zero, and multi-param forms all resolve without a heap
        // Vec per query (see `param_at` / `params_iter`).
        let mut t = test_terminal(5, 4);
        feed_str(&mut t, "\x1b[H");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (0, 0));
        feed_str(&mut t, "\x1b[0;0H");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (0, 0));
        feed_str(&mut t, "\x1b[2;3H");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (2, 1));
        // Subparam form (`:`) flattens the same way.
        feed_str(&mut t, "\x1b[3:4H");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (3, 2));
        // Relative moves default a missing/zero count to 1.
        feed_str(&mut t, "\x1b[1;1H\x1b[A");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (0, 0));
        feed_str(&mut t, "\x1b[1;1H\x1b[0C");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (1, 0));
    }

    #[test]
    fn insert_and_delete_lines_shift_rows() {
        let mut t = test_terminal(3, 3);
        feed_str(&mut t, "a\r\nb\r\nc");
        feed_str(&mut t, "\x1b[1;1H\x1b[1L");
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, ' ');
        assert_eq!(t.grid().cell(0, 1).unwrap().ch, 'a');
        feed_str(&mut t, "\x1b[1;1H\x1b[1M");
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, 'a');
    }

    #[test]
    fn decscusr_sets_shape_and_blink() {
        use crate::grid::CursorShape;
        let mut t = test_terminal(5, 2);
        feed_str(&mut t, "\x1b[0 q");
        assert_eq!(t.cursor_style().shape, CursorShape::Block);
        assert!(t.cursor_style().blinking);
        feed_str(&mut t, "\x1b[2 q");
        assert_eq!(t.cursor_style().shape, CursorShape::Block);
        assert!(!t.cursor_style().blinking);
        feed_str(&mut t, "\x1b[3 q");
        assert_eq!(t.cursor_style().shape, CursorShape::Underline);
        assert!(t.cursor_style().blinking);
        feed_str(&mut t, "\x1b[4 q");
        assert_eq!(t.cursor_style().shape, CursorShape::Underline);
        assert!(!t.cursor_style().blinking);
        feed_str(&mut t, "\x1b[5 q");
        assert_eq!(t.cursor_style().shape, CursorShape::Bar);
        assert!(t.cursor_style().blinking);
        feed_str(&mut t, "\x1b[6 q");
        assert_eq!(t.cursor_style().shape, CursorShape::Bar);
        assert!(!t.cursor_style().blinking);
        // Unknown Ps is ignored, keeping the previous style.
        feed_str(&mut t, "\x1b[9 q");
        assert_eq!(t.cursor_style().shape, CursorShape::Bar);
        assert!(!t.cursor_style().blinking);
    }

    #[test]
    fn decscusr_save_restore_and_reset() {
        use crate::grid::CursorShape;
        let mut t = test_terminal(5, 2);
        feed_str(&mut t, "\x1b[5 q");
        feed_str(&mut t, "\x1b7");
        feed_str(&mut t, "\x1b[3 q");
        assert_eq!(t.cursor_style().shape, CursorShape::Underline);
        feed_str(&mut t, "\x1b8");
        assert_eq!(t.cursor_style().shape, CursorShape::Bar);
        // Full reset restores blinking block.
        feed_str(&mut t, "\x1bc");
        assert_eq!(t.cursor_style(), crate::grid::CursorStyle::default());
    }

    #[test]
    fn decstbm_sets_region_and_homes() {
        let mut t = test_terminal(4, 5);
        feed_str(&mut t, "\x1b[2;4r");
        assert_eq!(t.grid().scroll_region(), (1, 3));
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (0, 0));
        // Empty params reset to full.
        feed_str(&mut t, "\x1b[r");
        assert_eq!(t.grid().scroll_region(), (0, 4));
        // Invalid region is ignored.
        feed_str(&mut t, "\x1b[4;2r");
        assert_eq!(t.grid().scroll_region(), (0, 4));
    }

    #[test]
    fn decom_makes_cup_relative() {
        let mut t = test_terminal(4, 5);
        feed_str(&mut t, "\x1b[2;4r\x1b[?6h");
        assert!(t.grid().origin_mode());
        // CUP 1;1 homes to the region top, not screen top.
        feed_str(&mut t, "\x1b[1;1H");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (0, 1));
        feed_str(&mut t, "\x1b[2;1H");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (0, 2));
        // VPA is relative too.
        feed_str(&mut t, "\x1b[1d");
        assert_eq!(t.grid().cursor().y, 1);
        feed_str(&mut t, "\x1b[?6l");
        assert!(!t.grid().origin_mode());
        feed_str(&mut t, "\x1b[1;1H");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (0, 0));
    }

    #[test]
    fn irm_and_decawm_toggle() {
        let mut t = test_terminal(5, 2);
        assert!(!t.grid().insert_mode());
        assert!(t.grid().auto_wrap());
        feed_str(&mut t, "\x1b[?4h");
        assert!(t.grid().insert_mode());
        feed_str(&mut t, "\x1b[?4l");
        assert!(!t.grid().insert_mode());
        // Non-private SM/RM also drive IRM.
        feed_str(&mut t, "\x1b[4h");
        assert!(t.grid().insert_mode());
        feed_str(&mut t, "\x1b[4l");
        assert!(!t.grid().insert_mode());
        feed_str(&mut t, "\x1b[?7l");
        assert!(!t.grid().auto_wrap());
        feed_str(&mut t, "abcdeF");
        // No wrap: last column overwritten, second row untouched.
        assert_eq!(t.grid().cell(4, 0).unwrap().ch, 'F');
        assert_eq!(t.grid().cell(0, 1).unwrap().ch, ' ');
        feed_str(&mut t, "\x1b[?7h");
        assert!(t.grid().auto_wrap());
    }

    #[test]
    fn reverse_index_inside_region_scrolls_down() {
        let mut t = test_terminal(3, 4);
        feed_str(&mut t, "a\r\nb\r\nc\r\nd");
        feed_str(&mut t, "\x1b[2;3r");
        // Move to region top (screen row 2, 1-based) then reverse-index.
        feed_str(&mut t, "\x1b[2;1H\x1bM");
        assert_eq!(t.grid().cell(0, 1).unwrap().ch, ' ');
        assert_eq!(t.grid().cell(0, 2).unwrap().ch, 'b');
    }

    #[test]
    fn full_reset_clears_margins_and_modes() {
        let mut t = test_terminal(4, 4);
        feed_str(&mut t, "\x1b[2;3r\x1b[?6h\x1b[?4h\x1b[?7l");
        feed_str(&mut t, "\x1bc");
        assert_eq!(t.grid().scroll_region(), (0, 3));
        assert!(!t.grid().origin_mode());
        assert!(!t.grid().insert_mode());
        assert!(t.grid().auto_wrap());
    }

    #[test]
    fn mouse_modes_enable_and_highest_wins() {
        use crate::grid::MouseMode;
        let mut t = test_terminal(5, 3);
        assert_eq!(t.mouse_mode(), MouseMode::Off);
        feed_str(&mut t, "\x1b[?1000h");
        assert_eq!(t.mouse_mode(), MouseMode::Press);
        feed_str(&mut t, "\x1b[?1002h");
        assert_eq!(t.mouse_mode(), MouseMode::Drag);
        feed_str(&mut t, "\x1b[?1003h");
        assert_eq!(t.mouse_mode(), MouseMode::Any);
        // Disabling the top level falls back to the next enabled.
        feed_str(&mut t, "\x1b[?1003l");
        assert_eq!(t.mouse_mode(), MouseMode::Drag);
        feed_str(&mut t, "\x1b[?1002l");
        assert_eq!(t.mouse_mode(), MouseMode::Press);
        feed_str(&mut t, "\x1b[?1000l");
        assert_eq!(t.mouse_mode(), MouseMode::Off);
    }

    #[test]
    fn mouse_sgr_focus_and_sync_modes() {
        let mut t = test_terminal(5, 3);
        assert!(!t.mouse_sgr());
        assert!(!t.focus_report());
        assert!(!t.in_sync());
        feed_str(&mut t, "\x1b[?1006h\x1b[?1004h\x1b[?2026h");
        assert!(t.mouse_sgr());
        assert!(t.focus_report());
        assert!(t.in_sync());
        // Sync nests; two ends are needed to leave.
        feed_str(&mut t, "\x1b[?2026h");
        feed_str(&mut t, "\x1b[?2026l");
        assert!(t.in_sync());
        feed_str(&mut t, "\x1b[?2026l");
        assert!(!t.in_sync());
        feed_str(&mut t, "\x1b[?1006l\x1b[?1004l");
        assert!(!t.mouse_sgr());
        assert!(!t.focus_report());
    }

    #[test]
    fn full_reset_clears_mouse_focus_and_sync() {
        use crate::grid::MouseMode;
        let mut t = test_terminal(5, 3);
        feed_str(&mut t, "\x1b[?1000h\x1b[?1006h\x1b[?1004h\x1b[?2026h");
        assert!(t.in_sync());
        feed_str(&mut t, "\x1bc");
        assert_eq!(t.mouse_mode(), MouseMode::Off);
        assert!(!t.mouse_sgr());
        assert!(!t.focus_report());
        assert!(!t.in_sync());
    }

    #[test]
    fn ich_inserts_blanks_and_shifts_right() {
        let mut t = test_terminal(5, 2);
        feed_str(&mut t, "abcde");
        feed_str(&mut t, "\x1b[1;2H\x1b[2@");
        let row: String = (0..5).map(|x| t.grid().cell(x, 0).unwrap().ch).collect();
        assert_eq!(row, "a  bc");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (1, 0));
    }

    #[test]
    fn dch_deletes_and_shifts_left() {
        let mut t = test_terminal(5, 2);
        feed_str(&mut t, "abcde");
        feed_str(&mut t, "\x1b[1;2H\x1b[2P");
        let row: String = (0..5).map(|x| t.grid().cell(x, 0).unwrap().ch).collect();
        assert_eq!(row, "ade  ");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (1, 0));
    }

    #[test]
    fn ech_erases_without_shifting() {
        let mut t = test_terminal(5, 2);
        feed_str(&mut t, "abcde");
        feed_str(&mut t, "\x1b[1;2H\x1b[2X");
        let row: String = (0..5).map(|x| t.grid().cell(x, 0).unwrap().ch).collect();
        assert_eq!(row, "a  de");
        assert_eq!((t.grid().cursor().x, t.grid().cursor().y), (1, 0));
    }

    #[test]
    fn char_ops_use_pen_bg() {
        let mut t = test_terminal(4, 1);
        feed_str(&mut t, "\x1b[41m");
        let red = crate::theme::Color::Indexed(1);
        feed_str(&mut t, "abcd");
        feed_str(&mut t, "\x1b[1;1H\x1b[1@");
        assert_eq!(t.grid().cell(0, 0).unwrap().bg, red);
        feed_str(&mut t, "\x1b[1;1H\x1b[1P");
        assert_eq!(t.grid().cell(3, 0).unwrap().bg, red);
        feed_str(&mut t, "\x1b[1;1H\x1b[1X");
        assert_eq!(t.grid().cell(0, 0).unwrap().bg, red);
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, ' ');
    }

    #[test]
    fn rep_repeats_last_graphic() {
        let mut t = test_terminal(6, 1);
        feed_str(&mut t, "a\x1b[3b");
        let row: String = (0..6).map(|x| t.grid().cell(x, 0).unwrap().ch).collect();
        assert_eq!(&row[..4], "aaaa");
        // No predecessor: no-op, no panic.
        let mut t = test_terminal(3, 1);
        feed_str(&mut t, "\x1b[3b");
        assert_eq!(t.grid().cell(0, 0).unwrap().ch, ' ');
        assert!(t.take_response().is_empty());
    }

    #[test]
    fn da_dsr_and_cpr_reply() {
        let mut t = test_terminal(5, 3);
        feed_str(&mut t, "\x1b[c");
        assert_eq!(t.take_response(), b"\x1b[?1;2c");
        feed_str(&mut t, "\x1b[>c");
        assert_eq!(t.take_response(), b"\x1b[>0;95;0c");
        feed_str(&mut t, "\x1b[5n");
        assert_eq!(t.take_response(), b"\x1b[0n");
        feed_str(&mut t, "\x1b[2;3H\x1b[6n");
        assert_eq!(t.take_response(), b"\x1b[2;3R");
        // Extended CPR form.
        feed_str(&mut t, "\x1b[?6n");
        assert_eq!(t.take_response(), b"\x1b[?2;3R");
    }

    #[test]
    fn cpr_is_origin_relative() {
        let mut t = test_terminal(4, 5);
        feed_str(&mut t, "\x1b[2;4r\x1b[?6h\x1b[1;1H\x1b[6n");
        assert_eq!(t.take_response(), b"\x1b[1;1R");
    }

    #[test]
    fn decrqm_reports_set_reset_and_unknown() {
        let mut t = test_terminal(5, 3);
        feed_str(&mut t, "\x1b[?25l\x1b[?25$p");
        assert_eq!(t.take_response(), b"\x1b[?25;2$y");
        feed_str(&mut t, "\x1b[?25h\x1b[?25$p");
        assert_eq!(t.take_response(), b"\x1b[?25;1$y");
        feed_str(&mut t, "\x1b[?9999$p");
        assert_eq!(t.take_response(), b"\x1b[?9999;0$y");
        // ANSI (non-private) IRM.
        feed_str(&mut t, "\x1b[4$p");
        assert_eq!(t.take_response(), b"\x1b[4;2$y");
        feed_str(&mut t, "\x1b[4h\x1b[4$p");
        assert_eq!(t.take_response(), b"\x1b[4;1$y");
    }
}
