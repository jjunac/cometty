//! Cell + pen types and blank-cell constructors.

use crate::theme::{Color, Rgb, Theme};
use std::ops::Deref;

use super::Grid;

/// SGR underline style (`CSI 4[:style] m`).
/// `Single` is plain `CSI 4 m`; `Double/Curly/Dotted/Dashed` come from
/// `CSI 4:2-5 m`. Curly/dotted/dashed render as single for now but are
/// stored distinctly for future shaping.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UnderlineStyle {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

impl UnderlineStyle {
    pub fn is_active(self) -> bool {
        !matches!(self, UnderlineStyle::None)
    }
}

/// A terminal cell holds one grapheme cluster: `ch` is the first char and
/// `extra` carries the rest (`combining` marks, `ZWJ` sequences, `VS16`,
/// skin tones, flags). `width` is the display width: `0` = wide
/// continuation placeholder, `1` = narrow, `2` = wide lead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub extra: Option<String>,
    pub width: u8,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub inverse: bool,
    pub strikethrough: bool,
    pub overline: bool,
    pub underline: UnderlineStyle,
    pub underline_color: Option<Color>,
    /// OSC 8 hyperlink id into the grid's interned URI table
    /// (`None` = not part of a link). Continuations inherit their lead's id.
    pub hyperlink: Option<u16>,
}

/// Appearance is independent of a cell's text, including on blank columns.
/// Compact history shares consecutive equal styles across row boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellStyle {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub inverse: bool,
    pub strikethrough: bool,
    pub overline: bool,
    pub underline: UnderlineStyle,
    pub underline_color: Option<Color>,
    pub hyperlink: Option<u16>,
}

impl CellStyle {
    pub const DEFAULT: Self = Self {
        fg: Color::Default,
        bg: Color::Default,
        bold: false,
        dim: false,
        italic: false,
        inverse: false,
        strikethrough: false,
        overline: false,
        underline: UnderlineStyle::None,
        underline_color: None,
        hyperlink: None,
    };
}

impl From<&Cell> for CellStyle {
    fn from(c: &Cell) -> Self {
        Self {
            fg: c.fg,
            bg: c.bg,
            bold: c.bold,
            dim: c.dim,
            italic: c.italic,
            inverse: c.inverse,
            strikethrough: c.strikethrough,
            overline: c.overline,
            underline: c.underline,
            underline_color: c.underline_color,
            hyperlink: c.hyperlink,
        }
    }
}

/// Borrowed text plus inline appearance. Unlike `&Cell`, this can refer to a
/// compact row without allocating a `String` for every cluster tail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRef<'a> {
    pub ch: char,
    pub extra: Option<&'a str>,
    pub width: u8,
    pub style: CellStyle,
}

impl<'a> From<&'a Cell> for CellRef<'a> {
    fn from(c: &'a Cell) -> Self {
        Self {
            ch: c.ch,
            extra: c.extra.as_deref(),
            width: c.width,
            style: c.into(),
        }
    }
}

impl Deref for CellRef<'_> {
    type Target = CellStyle;
    fn deref(&self) -> &CellStyle {
        &self.style
    }
}

impl CellRef<'_> {
    /// Theme-following structural blank (resize padding, `WidePad` margin cell,
    /// empty line fill). Resolves against the active theme at render time.
    pub const DEFAULT_BLANK: CellRef<'static> = CellRef {
        ch: ' ',
        extra: None,
        width: 1,
        style: CellStyle::DEFAULT,
    };

    #[inline]
    pub fn is_default_blank(self) -> bool {
        self.ch == ' '
            && self.extra.is_none()
            && self.width == 1
            && self.style == CellStyle::DEFAULT
    }

    pub fn to_cell(self) -> Cell {
        let s = self.style;
        Cell {
            ch: self.ch,
            extra: self.extra.map(Into::into),
            width: self.width,
            fg: s.fg,
            bg: s.bg,
            bold: s.bold,
            dim: s.dim,
            italic: s.italic,
            inverse: s.inverse,
            strikethrough: s.strikethrough,
            overline: s.overline,
            underline: s.underline,
            underline_color: s.underline_color,
            hyperlink: s.hyperlink,
        }
    }

    pub fn cluster(self) -> String {
        if self.width == 0 {
            return " ".into();
        }
        let mut text = String::with_capacity(self.ch.len_utf8() + self.extra.map_or(0, str::len));
        text.push(self.ch);
        if let Some(extra) = self.extra {
            text.push_str(extra);
        }
        text
    }

    pub fn copy_into(self, dst: &mut Cell) {
        // Reuse an unchanged owned tail in the viewport snapshot.
        let extra = if dst.extra.as_deref() == self.extra {
            dst.extra.take()
        } else {
            self.extra.map(Into::into)
        };
        *dst = Self {
            extra: None,
            ..self
        }
        .to_cell();
        dst.extra = extra;
    }
}

impl Cell {
    fn resolved_fg(&self, theme: &Theme) -> Rgb {
        match self.fg {
            Color::Indexed(idx) if self.bold && theme.bold_is_bright && idx < 8 => {
                theme.palette_color(idx + 8)
            }
            color => color.resolve_fg(theme),
        }
    }

    /// Effective foreground after theme resolution, optional bold-is-bright
    /// promotion, inverse, and dim (dim applies to text only).
    pub fn effective_fg(&self, theme: &Theme) -> Rgb {
        let base = if self.inverse {
            self.bg.resolve_bg(theme)
        } else {
            self.resolved_fg(theme)
        };
        if self.dim { base.dimmed() } else { base }
    }

    /// Effective background after theme resolution and inverse (selection
    /// overrides at paint).
    pub fn effective_bg(&self, theme: &Theme) -> Rgb {
        if self.inverse {
            self.resolved_fg(theme)
        } else {
            self.bg.resolve_bg(theme)
        }
    }

    /// Full cluster text for shaping / copy (`ch` + `extra`).
    /// Continuations return a single space (they are skipped by callers).
    pub fn cluster(&self) -> String {
        if self.width == 0 {
            return " ".to_string();
        }
        let mut s = String::with_capacity(
            self.ch.len_utf8() + self.extra.as_ref().map(|e| e.len()).unwrap_or(0),
        );
        s.push(self.ch);
        if let Some(extra) = self.extra.as_ref() {
            s.push_str(extra);
        }
        s
    }

    /// True for the trailing placeholder of a double-width cell.
    #[allow(dead_code)]
    pub fn is_continuation(&self) -> bool {
        self.width == 0
    }

    /// True for the lead half of a double-width cell.
    #[allow(dead_code)]
    pub fn is_wide_lead(&self) -> bool {
        self.width == 2
    }

    /// True for a narrow space with no cluster tail and completely default
    /// styling (`Color::Default` fg/bg, no attributes, no hyperlink).
    #[inline]
    pub fn is_default_blank(&self) -> bool {
        CellRef::from(self).is_default_blank()
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            extra: None,
            width: 1,
            fg: Color::Default,
            bg: Color::Default,
            bold: false,
            dim: false,
            italic: false,
            inverse: false,
            strikethrough: false,
            overline: false,
            underline: UnderlineStyle::None,
            underline_color: None,
            hyperlink: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub x: usize,
    pub y: usize,
}

impl Cursor {
    /// This position clamped inside a `cols` × `rows` grid.
    pub(crate) fn clamped(self, cols: usize, rows: usize) -> Self {
        Self {
            x: self.x.min(cols.saturating_sub(1)),
            y: self.y.min(rows.saturating_sub(1)),
        }
    }
}

/// DECSCUSR cursor shape (`CSI Ps SP q`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bold_is_bright_follows_theme_flag_for_standard_ansi_fg_only() {
        let promoted = Theme::iterm().with_bold_is_bright(true);
        let unpromoted = Theme::iterm().with_bold_is_bright(false);
        let tokyo = Theme::tokyo_night();
        assert!(promoted.bold_is_bright);
        assert!(!unpromoted.bold_is_bright);
        assert!(tokyo.bold_is_bright);

        // Bold + ANSI 0..=7 promotes to 8..=15 when enabled, and stays on 0..=7
        // when disabled.
        for idx in 0..8_u8 {
            let bold_cell = Cell {
                fg: Color::Indexed(idx),
                bg: Color::Indexed(idx),
                bold: true,
                ..Cell::default()
            };
            assert_eq!(bold_cell.effective_fg(&promoted), promoted.ansi(idx + 8));
            assert_eq!(bold_cell.effective_bg(&promoted), promoted.ansi(idx));
            assert_eq!(bold_cell.effective_fg(&unpromoted), unpromoted.ansi(idx));
            assert_eq!(bold_cell.effective_fg(&tokyo), tokyo.ansi(idx + 8));
            assert_eq!(
                bold_cell.effective_fg(&tokyo.with_bold_is_bright(false)),
                tokyo.ansi(idx)
            );

            let normal_cell = Cell {
                fg: Color::Indexed(idx),
                bold: false,
                ..Cell::default()
            };
            assert_eq!(normal_cell.effective_fg(&promoted), promoted.ansi(idx));
        }

        // Bright ANSI, 256-color extended indices, Default, and Truecolor are untouched.
        let bright = Cell {
            fg: Color::Indexed(8),
            bold: true,
            ..Cell::default()
        };
        assert_eq!(bright.effective_fg(&promoted), promoted.ansi(8));
        let extended = Cell {
            fg: Color::Indexed(196),
            bold: true,
            ..Cell::default()
        };
        assert_eq!(
            extended.effective_fg(&promoted),
            promoted.palette_color(196)
        );
        let default_fg = Cell {
            fg: Color::Default,
            bold: true,
            ..Cell::default()
        };
        assert_eq!(default_fg.effective_fg(&promoted), promoted.foreground);
        let rgb = Rgb::new(10, 20, 30);
        let truecolor = Cell {
            fg: Color::Rgb(rgb),
            bold: true,
            ..Cell::default()
        };
        assert_eq!(truecolor.effective_fg(&promoted), rgb);

        // Inverse swaps the brightened fg into bg; dim applies after promotion.
        let inv = Cell {
            fg: Color::Indexed(0),
            bg: Color::Default,
            bold: true,
            inverse: true,
            ..Cell::default()
        };
        assert_eq!(inv.effective_fg(&promoted), promoted.background);
        assert_eq!(inv.effective_bg(&promoted), promoted.ansi(8));
        assert_eq!(inv.effective_bg(&unpromoted), unpromoted.ansi(0));

        let dim = Cell {
            fg: Color::Indexed(0),
            bold: true,
            dim: true,
            ..Cell::default()
        };
        assert_eq!(dim.effective_fg(&promoted), promoted.ansi(8).dimmed());
        assert_eq!(dim.effective_fg(&unpromoted), unpromoted.ansi(0).dimmed());
    }
}

/// DECSCUSR cursor style: shape + blink phase.
/// `blinking == true` follows the app blink timer; `false` is steady.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorStyle {
    pub shape: CursorShape,
    pub blinking: bool,
}

impl Default for CursorStyle {
    fn default() -> Self {
        Self {
            shape: CursorShape::Block,
            blinking: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pen {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub inverse: bool,
    pub strikethrough: bool,
    pub overline: bool,
    pub underline: UnderlineStyle,
    pub underline_color: Option<Color>,
}

impl Default for Pen {
    fn default() -> Self {
        Self {
            fg: Color::Default,
            bg: Color::Default,
            bold: false,
            dim: false,
            italic: false,
            inverse: false,
            strikethrough: false,
            overline: false,
            underline: UnderlineStyle::None,
            underline_color: None,
        }
    }
}

impl Grid {
    pub(crate) fn blank_cell(&self) -> Cell {
        Cell::default()
    }

    /// BCE erase cell: blank char with current pen bg, default fg/attrs.
    /// Used by ED/EL, clear, and IL/DL/scroll fill. `blank_cell()` stays for
    /// structural fills (resize growth, fresh alt buffer) that must not
    /// inherit the pen bg.
    pub(crate) fn erase_cell(&self) -> Cell {
        Cell {
            bg: self.pen.bg,
            ..Cell::default()
        }
    }

    /// Trailing placeholder for a double-width lead. Inherits the lead's
    /// style so cursor/selection painting stays consistent; text callers
    /// skip continuations. Carries the current hyperlink so both halves of
    /// a linked wide cluster share one id (runs stay contiguous).
    pub(crate) fn placeholder_cell(&self) -> Cell {
        Cell {
            ch: ' ',
            extra: None,
            width: 0,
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
        }
    }

    pub fn blank_row(&self) -> super::Row {
        super::Row::new(vec![self.blank_cell(); self.cols])
    }

    pub(crate) fn default_pen(&self) -> Pen {
        Pen::default()
    }
}
