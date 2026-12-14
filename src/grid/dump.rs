//! Primary-screen dump as replayable VT text, for session scrollback.
//!
//! The format is what a program would have printed: clusters, SGR, OSC 8
//! and CRLF. It stays independent of the compact history encoding, and
//! replaying it through `Terminal::feed` re-applies every history cap.

use std::io::Write as _;

use crate::theme::Color;

use super::cell::CellStyle;
use super::{Grid, RowView, RowWrap, UnderlineStyle};

impl Grid {
    /// History (oldest first) plus the primary screen, never the alternate
    /// one: a quit inside vim/less keeps the shell's rows. Trailing blank
    /// screen rows and trailing default-blank cells are dropped. Hard-broken
    /// rows end in CRLF so the cursor of a replaying terminal lands on a fresh
    /// line; soft-wrapped rows omit CRLF so replay preserves wrapped links.
    pub fn dump_primary(&self) -> Vec<u8> {
        let live = if self.in_alt {
            self.saved_main.as_ref().map_or(&[][..], |main| &main.cells)
        } else {
            &self.cells
        };
        let default = CellStyle::DEFAULT;
        let used = live
            .iter()
            .rposition(|row| row.iter().any(|c| !c.is_default_blank()))
            .map_or(0, |last| last + 1);
        let mut dump = Dump {
            grid: self,
            out: Vec::new(),
            default,
            style: default,
            link: None,
        };
        let sb = self.scrollback.visual_len();
        let total = sb + used;
        let first_live_is_wide = used > 0 && live[0].first().is_some_and(|cell| cell.width == 2);
        let mut from_wrap = false;
        self.for_each_history_row(0, sb, |idx, row| {
            let has_next = idx + 1 < total;
            let next_is_wide = if idx + 1 < sb {
                // Inside history, `RowWrap::WidePad` is emitted only directly
                // before a wide-lead sub-row.
                true
            } else {
                first_live_is_wide
            };
            from_wrap = dump.row(row, has_next, next_is_wide, from_wrap);
        });
        for i in 0..used {
            let row = Self::live_row_view(&live[i]);
            let has_next = i + 1 < used;
            let next_is_wide = has_next && live[i + 1].first().is_some_and(|cell| cell.width == 2);
            from_wrap = dump.row(row, has_next, next_is_wide, from_wrap);
        }
        dump.set_link(None);
        dump.out
    }
}

struct Dump<'a> {
    grid: &'a Grid,
    out: Vec<u8>,
    /// The grid theme's default style, emitted as `SGR 0` so restored
    /// default-colored text follows the theme of the restoring terminal.
    default: CellStyle,
    style: CellStyle,
    link: Option<u16>,
}

impl Dump<'_> {
    fn row(
        &mut self,
        row: RowView<'_>,
        has_next: bool,
        next_is_wide: bool,
        from_wrap: bool,
    ) -> bool {
        // Only omit CRLF for soft-wrapped rows that have a following dumped
        // row (and for WidePad, only when the following row still begins with
        // a wide character that will re-trigger the margin pad on replay).
        let wrap = if has_next {
            match row.wrap() {
                RowWrap::Soft => RowWrap::Soft,
                RowWrap::WidePad if next_is_wide => RowWrap::WidePad,
                _ => RowWrap::None,
            }
        } else {
            RowWrap::None
        };
        let limit = if wrap == RowWrap::WidePad {
            row.len().saturating_sub(1)
        } else {
            row.len()
        };
        // Default blanks are only written once something follows them (or to
        // fill up to the wrap margin on a soft-wrapped row).
        let mut blanks = 0usize;
        let mut wrote_any = false;
        let mut first_bg_colored = false;
        for cell in row.iter().take(limit) {
            if cell.width == 0 {
                continue;
            }
            if cell.is_default_blank() {
                blanks += 1;
                continue;
            }
            if blanks > 0 {
                if !wrote_any {
                    wrote_any = true;
                }
                self.set_style(self.default);
                self.set_link(None);
                self.out.resize(self.out.len() + blanks, b' ');
                blanks = 0;
            }
            if !wrote_any {
                wrote_any = true;
                first_bg_colored = cell.style.bg != Color::Default;
            }
            self.set_style(cell.style);
            self.set_link(cell.hyperlink);
            let mut buf = [0u8; 4];
            let ch = if cell.ch.is_control() { ' ' } else { cell.ch };
            self.out
                .extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            if let Some(extra) = cell.extra {
                for ch in extra.chars().filter(|c| !c.is_control()) {
                    self.out
                        .extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
            }
        }
        if wrap.is_wrapped() {
            if blanks > 0 {
                self.set_style(self.default);
                self.set_link(None);
                self.out.resize(self.out.len() + blanks, b' ');
            }
            return true;
        }
        if from_wrap && !wrote_any {
            // Trigger the pending wrap from the previous row when this
            // continuation row is all default blanks.
            self.set_style(self.default);
            self.set_link(None);
            self.out.push(b' ');
        }
        // A colored pen would paint the next row's scroll fill (BCE). If a
        // soft-wrapped continuation started with a colored bg, that wrap's
        // scroll fill painted the tail too; clear it back to default.
        self.set_style(self.default);
        if from_wrap && first_bg_colored && blanks > 0 {
            self.out.extend_from_slice(b"\x1b[K");
        }
        self.out.extend_from_slice(b"\r\n");
        false
    }

    fn set_style(&mut self, style: CellStyle) {
        let style = CellStyle {
            hyperlink: None,
            ..style
        };
        if style == self.style {
            return;
        }
        self.style = style;
        let out = &mut self.out;
        out.extend_from_slice(b"\x1b[0");
        for (on, code) in [
            (style.bold, "1"),
            (style.dim, "2"),
            (style.italic, "3"),
            (style.inverse, "7"),
            (style.strikethrough, "9"),
            (style.overline, "53"),
        ] {
            if on {
                out.push(b';');
                out.extend_from_slice(code.as_bytes());
            }
        }
        match style.underline {
            UnderlineStyle::None => {}
            UnderlineStyle::Single => out.extend_from_slice(b";4"),
            UnderlineStyle::Double => out.extend_from_slice(b";4:2"),
            UnderlineStyle::Curly => out.extend_from_slice(b";4:3"),
            UnderlineStyle::Dotted => out.extend_from_slice(b";4:4"),
            UnderlineStyle::Dashed => out.extend_from_slice(b";4:5"),
        }
        match style.fg {
            Color::Default => {}
            Color::Indexed(n) if n < 8 => {
                let _ = write!(out, ";{}", 30 + n);
            }
            Color::Indexed(n) if n < 16 => {
                let _ = write!(out, ";{}", 90 + (n - 8));
            }
            Color::Indexed(n) => {
                let _ = write!(out, ";38;5;{n}");
            }
            Color::Rgb(c) => {
                let _ = write!(out, ";38;2;{};{};{}", c.r, c.g, c.b);
            }
        }
        match style.bg {
            Color::Default => {}
            Color::Indexed(n) if n < 8 => {
                let _ = write!(out, ";{}", 40 + n);
            }
            Color::Indexed(n) if n < 16 => {
                let _ = write!(out, ";{}", 100 + (n - 8));
            }
            Color::Indexed(n) => {
                let _ = write!(out, ";48;5;{n}");
            }
            Color::Rgb(c) => {
                let _ = write!(out, ";48;2;{};{};{}", c.r, c.g, c.b);
            }
        }
        match style.underline_color {
            None | Some(Color::Default) => {}
            Some(Color::Indexed(n)) => {
                let _ = write!(out, ";58:5:{n}");
            }
            Some(Color::Rgb(c)) => {
                let _ = write!(out, ";58:2:{}:{}:{}", c.r, c.g, c.b);
            }
        }
        out.push(b'm');
    }

    fn set_link(&mut self, link: Option<u16>) {
        // A URI that could end the OSC early is dropped, not escaped.
        let link = link.filter(|&id| {
            self.grid
                .hyperlink_uri(id)
                .is_some_and(|uri| !uri.chars().any(char::is_control))
        });
        if link == self.link {
            return;
        }
        self.link = link;
        let uri = link
            .and_then(|id| self.grid.hyperlink_uri(id))
            .unwrap_or("");
        let _ = write!(self.out, "\x1b]8;;{uri}\x1b\\");
    }
}

#[cfg(test)]
mod tests {
    use crate::term::Terminal;
    use crate::theme::Theme;

    fn lines(t: &Terminal, count: usize) -> Vec<Vec<super::super::Cell>> {
        (0..count)
            .map(|i| t.grid().global_line_cells(i).expect("line"))
            .collect()
    }

    /// History plus a screen mixing styles, links, wide/combining text.
    fn rich() -> (Terminal, usize) {
        let mut a = Terminal::new(20, 5, Theme::default());
        for i in 0..30 {
            a.feed(format!("line {i}\r\n").as_bytes());
        }
        a.feed(b"\x1b[1;31mbold red\x1b[0m \x1b[4:3;58:2:1:2:3mcurly\x1b[0m\r\n");
        a.feed("wide 漢字 e\u{301} 👍🏽\r\n".as_bytes());
        a.feed(b"\x1b]8;;https://example.com\x1b\\link me\x1b]8;;\x1b\\ after\r\n");
        a.feed(b"\x1b[38;2;10;20;30;48;5;196m true \x1b[0m\x1b[44m\x1b[K\x1b[0m\r\n");
        a.feed(b"\x1b[2;7;9;53mattrs\x1b[0m\r\n");
        a.feed(format!("{}\r\n{}\r\n", "x".repeat(20), "y".repeat(25)).as_bytes());
        let count = a.grid().scrollback_len() + a.grid().cursor().y;
        (a, count)
    }

    /// At most 1–7 bytes per read, so escapes and UTF-8 straddle chunks.
    struct Trickle<'a>(&'a [u8], usize);

    impl std::io::Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.1 = self.1 % 7 + 1;
            let n = self.1.min(buf.len()).min(self.0.len());
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    #[test]
    fn replay_reproduces_history_and_screen() {
        let (a, count) = rich();
        let dump = a.dump_scrollback();
        let mut b = Terminal::new(20, 5, Theme::default());
        b.replay(dump.as_slice()).unwrap();
        assert_eq!(lines(&b, count), lines(&a, count));
        let link = b.grid().hyperlink_id_at(count - 6, 0).expect("link kept");
        assert_eq!(b.grid().hyperlink_uri(link), Some("https://example.com"));
        assert_eq!(b.grid().cursor().x, 0, "replay ends on a fresh line");
    }

    #[test]
    fn default_text_is_plain_and_blank_tail_is_trimmed() {
        let mut t = Terminal::new(20, 5, Theme::default());
        t.feed(b"plain   \r\n\r\nend");
        assert_eq!(t.dump_scrollback(), b"plain\r\n\r\nend\r\n");
        assert!(
            Terminal::new(20, 5, Theme::default())
                .dump_scrollback()
                .is_empty()
        );
    }

    #[test]
    fn alternate_screen_is_never_dumped() {
        let mut t = Terminal::new(20, 5, Theme::default());
        t.feed(b"shell$ vim\r\n\x1b[?1049h\x1b[HVIM BUFFER");
        assert!(t.is_alt());
        assert_eq!(t.dump_scrollback(), b"shell$ vim\r\n");
    }

    #[test]
    fn replay_drops_replies_clipboard_and_open_state() {
        let hostile = b"\x1b[6n\x1b]52;c;aGk=\x07\x1b]8;;https://x.test\x1b\\\x1b[31mopen";
        let mut fed = Terminal::new(20, 5, Theme::default());
        fed.feed(b"\x1b[6n");
        assert!(!fed.take_response().is_empty(), "a live feed does reply");

        let mut t = Terminal::new(20, 5, Theme::default());
        t.replay(&hostile[..]).unwrap();
        assert!(t.take_response().is_empty());
        assert!(t.take_clipboard().is_empty());
        assert_eq!(t.grid().current_hyperlink(), None);
        assert_eq!(t.grid().pen(), t.grid().default_pen());
        t.replay(&b"\x1b]0;unterminated"[..]).unwrap();
        t.feed(b"ok");
        assert_eq!(t.grid().cell(4, 0).unwrap().ch, 'o', "printing resumes");
    }

    #[test]
    fn chunked_replay_matches_whole_replay() {
        let (a, count) = rich();
        let dump = a.dump_scrollback();
        let mut whole = Terminal::new(20, 5, Theme::default());
        whole.replay(dump.as_slice()).unwrap();
        let mut chunked = Terminal::new(20, 5, Theme::default());
        chunked.replay(Trickle(&dump, 0)).unwrap();
        assert_eq!(lines(&chunked, count), lines(&whole, count));
        assert_eq!(chunked.grid().cursor().x, whole.grid().cursor().x);
        assert_eq!(chunked.grid().cursor().y, whole.grid().cursor().y);
        let link = chunked
            .grid()
            .hyperlink_id_at(count - 6, 0)
            .expect("link kept");
        assert_eq!(
            chunked.grid().hyperlink_uri(link),
            Some("https://example.com")
        );
    }

    #[test]
    fn split_replies_and_clipboard_requests_are_still_dropped() {
        let hostile = b"\x1b[6n\x1b[c\x1b]52;c;aGk=\x07text";
        let mut t = Terminal::new(20, 5, Theme::default());
        t.replay(Trickle(hostile, 0)).unwrap();
        assert!(t.take_response().is_empty());
        assert!(t.take_clipboard().is_empty());
    }

    #[test]
    fn dump_after_theme_switch_trims_blanks_and_follows_restoring_theme() {
        use crate::theme::{Color, Rgb};

        let mut t = Terminal::new(20, 5, Theme::tokyo_night());
        t.feed(b"plain \x1b[31mR\x1b[104mB\x1b[0;38;2;1;2;3mT\x1b[0;4;58:5:6mU\x1b[0m   ");
        // Switching theme before quit must not turn old default blanks into
        // explicit truecolor runs.
        t.set_theme(Theme::vscode());
        let dump = t.dump_scrollback();
        let text = String::from_utf8_lossy(&dump);
        assert!(
            text.starts_with("plain "),
            "plain text stays plain: {text:?}"
        );
        assert!(
            text.ends_with("\x1b[0m\r\n"),
            "trailing default blanks stay trimmed: {text:?}"
        );

        let restoring = Theme::tomorrow_night();
        let mut replayed = Terminal::new(20, 5, restoring);
        replayed.replay(dump.as_slice()).unwrap();
        assert_eq!(lines(&replayed, 1), lines(&t, 1));
        let row = replayed.grid().global_line_cells(0).unwrap();
        assert_eq!(row[0].fg, Color::Default);
        assert_eq!(row[0].effective_fg(&restoring), restoring.foreground);
        assert_eq!(row[6].fg, Color::Indexed(1));
        assert_eq!(row[6].effective_fg(&restoring), restoring.ansi(1));
        assert_eq!(row[7].bg, Color::Indexed(12));
        assert_eq!(row[7].effective_bg(&restoring), restoring.ansi(12));
        assert_eq!(row[8].fg, Color::Rgb(Rgb::new(1, 2, 3)));
        assert_eq!(row[9].underline_color, Some(Color::Indexed(6)));
    }

    #[test]
    fn dump_and_replay_preserve_soft_wrap_wide_pad_and_bce_tails() {
        use super::super::RowWrap;
        let mut a = Terminal::new(12, 4, Theme::default());
        // 1. Exact-width hard-broken line (`RowWrap::None`).
        a.feed(b"123456789012\r\n");
        // 2. Soft-wrapped plain-text URL across 2 rows (`RowWrap::Soft`).
        a.feed(b"https://a.bc/long\r\n");
        // 3. Wide-char margin wrap (`RowWrap::WidePad`): 11 ASCII + wide `中`.
        a.feed("12345678901中z\r\n".as_bytes());
        // 4. Colored-bg soft wrap where continuation tail is default-blank (EL 0).
        a.feed(b"\x1b[44mabcdefghijklmno\x1b[0m\x1b[K\r\n");

        let count = a.grid().scrollback_len() + a.grid().cursor().y;
        let wraps_a: Vec<RowWrap> = (0..count)
            .map(|i| a.grid().global_line(i).unwrap().wrap())
            .collect();
        assert_eq!(
            wraps_a,
            vec![
                RowWrap::None,
                RowWrap::Soft,
                RowWrap::None,
                RowWrap::WidePad,
                RowWrap::None,
                RowWrap::Soft,
                RowWrap::None,
            ]
        );

        let dump = a.dump_scrollback();
        let mut b = Terminal::new(12, 4, Theme::default());
        b.replay(dump.as_slice()).unwrap();
        assert_eq!(lines(&b, count), lines(&a, count));
        let wraps_b: Vec<RowWrap> = (0..count)
            .map(|i| b.grid().global_line(i).unwrap().wrap())
            .collect();
        assert_eq!(wraps_b, wraps_a);
        // The restored soft-wrapped URL stays clickable across both lines.
        let ctx = crate::links::LinkContext::web_only(true);
        let expected = Some(crate::links::LinkTarget::Url(
            "https://a.bc/long".to_string(),
        ));
        assert_eq!(
            crate::links::detected_link_at_in_grid_with_probe(b.grid(), 1, 2, &ctx, |_| false),
            expected
        );
        assert_eq!(
            crate::links::detected_link_at_in_grid_with_probe(b.grid(), 2, 2, &ctx, |_| false),
            expected
        );
    }
}
