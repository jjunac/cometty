//! Color themes for cometty.
//!
//! All color decisions live here so supporting a new theme later only means
//! adding a `Theme` constructor (and eventually a `--theme` flag / config
//! lookup via [`Theme::from_name`]). The rest of the codebase (`grid`, `term`,
//! `renderer`) only reads colors through `Theme`.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// Semantic terminal cell/pen color, resolved against the active [`Theme`] at
/// render time so switching themes immediately updates already-open tabs
/// (live screen, alternate screen, scrollback, and active/saved pens).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Color {
    /// Active theme's default foreground or background (SGR 0 / 39 / 49,
    /// structural blanks, default-bg erases).
    #[default]
    Default,
    /// xterm 256-color palette index: `0..16` follow the active theme's ANSI
    /// palette; `16..=255` are the fixed 6×6×6 color cube and 24-step
    /// grayscale ramp.
    Indexed(u8),
    /// Explicit 24-bit truecolor (SGR 38;2 / 48;2 / 58;2); theme-independent.
    Rgb(Rgb),
}

impl Color {
    /// Resolve as a foreground (or explicit underline) color under `theme`.
    pub fn resolve_fg(self, theme: &Theme) -> Rgb {
        theme.tint(match self {
            Self::Default => theme.foreground,
            Self::Indexed(idx) => theme.palette_color(idx),
            Self::Rgb(rgb) => rgb,
        })
    }

    /// Resolve as a background color under `theme`.
    pub fn resolve_bg(self, theme: &Theme) -> Rgb {
        theme.tint(match self {
            Self::Default => theme.background,
            Self::Indexed(idx) => theme.palette_color(idx),
            Self::Rgb(rgb) => rgb,
        })
    }
}

const fn cube_channel(v: usize) -> u8 {
    if v == 0 { 0 } else { (55 + v * 40) as u8 }
}

/// Fixed xterm 256-color entries `16..=255`: the 6×6×6 color cube (`16..232`)
/// followed by the 24-step grayscale ramp (`232..=255`).
const EXTENDED_PALETTE: [Rgb; 240] = {
    let mut table = [Rgb::new(0, 0, 0); 240];
    let mut idx = 16usize;
    while idx < 232 {
        let i = idx - 16;
        let r = (i / 36) % 6;
        let g = (i / 6) % 6;
        let b = i % 6;
        table[idx - 16] = Rgb::new(cube_channel(r), cube_channel(g), cube_channel(b));
        idx += 1;
    }
    while idx < 256 {
        let v = (8 + (idx - 232) * 10) as u8;
        table[idx - 16] = Rgb::new(v, v, v);
        idx += 1;
    }
    table
};

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// sRGB bytes as linear-light values for the GPU.
    ///
    /// The wgpu surface is an sRGB format, so fragment output and clear
    /// colors are treated as linear and encoded to sRGB on store. Passing
    /// the naive `c / 255.0` values would double-apply the transfer curve
    /// and render dark colors (e.g. `#1E1E1E`) much too light. Background
    /// geometry converts colors for many cells per frame, so each channel is
    /// read from a 256-entry table rather than recomputed with `powf`.
    pub fn as_linear_f32_array(&self) -> [f32; 3] {
        let table = srgb_to_linear_table();
        [
            table[usize::from(self.r)],
            table[usize::from(self.g)],
            table[usize::from(self.b)],
        ]
    }

    pub fn as_glyphon_color(&self) -> glyphon::Color {
        glyphon::Color::rgb(self.r, self.g, self.b)
    }

    pub fn as_egui_color(&self) -> egui::Color32 {
        egui::Color32::from_rgb(self.r, self.g, self.b)
    }

    /// Dimmed (faint, SGR 2) variant: simple 55% scale of each channel.
    /// Matches the overlay dim factor style; applied to the effective
    /// foreground only, never the background.
    pub fn dimmed(self) -> Self {
        let scale = |c: u8| ((c as f32 * 0.55).round().clamp(0.0, 255.0)) as u8;
        Self::new(scale(self.r), scale(self.g), scale(self.b))
    }
}

/// The sRGB transfer function for one 8-bit channel, evaluated once per
/// byte value to fill [`srgb_to_linear_table`].
fn srgb_channel_to_linear(byte: u8) -> f32 {
    let c = byte as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb_to_linear_table() -> &'static [f32; 256] {
    static TABLE: std::sync::LazyLock<[f32; 256]> =
        std::sync::LazyLock::new(|| std::array::from_fn(|i| srgb_channel_to_linear(i as u8)));
    &TABLE
}

/// A full terminal color scheme.
///
/// `palette[0..8]` are the normal ANSI colors, `palette[8..16]` the bright
/// variants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub name: &'static str,
    /// Human-readable display name for UI/menu items.
    pub label: &'static str,
    pub foreground: Rgb,
    pub background: Rgb,
    pub selection: Rgb,
    pub palette: [Rgb; 16],
    pub scrollbar_track: Rgb,
    pub scrollbar_thumb: Rgb,
    pub scrollbar_hover: Rgb,
    pub tab_active_bg: Rgb,
    pub tab_border: Rgb,
    /// Find-bar highlight for every match (`Cmd/Ctrl+F`), dim so the current
    /// one stands out.
    pub search_match: Rgb,
    /// Find-bar highlight for the current match.
    pub search_active: Rgb,
    /// Link/URL hint underline (hyperlinks are only underlined, never
    /// recolored, so the app's own styling stays intact).
    pub link: Rgb,
    /// Promote bold standard ANSI foreground colors (`0..=7`) to their bright
    /// counterparts (`8..=15`), matching classic terminals like iTerm2 and
    /// VS Code. Defaults to `true` across all built-in themes and can be
    /// overridden via `[theme] bold_is_bright`.
    pub bold_is_bright: bool,
    /// Blend every resolved cell color this many percent (`0..=100`) toward
    /// the background: how unfocused split panes are dimmed. Applied where
    /// colors resolve, so truecolor cells dim too. `0` leaves colors alone.
    pub pane_dim_pct: u8,
}

impl Theme {
    /// VS Code Dark+ integrated terminal defaults (`dark` column of
    /// `terminal.ansi*` in `terminalColorRegistry.ts`, plus `terminal.foreground`
    /// `#CCCCCC` and the Dark+ editor background `#1E1E1E`).
    pub const fn vscode() -> Self {
        Self {
            name: "vscode",
            label: "VS Code",
            foreground: Rgb::new(0xCC, 0xCC, 0xCC),
            background: Rgb::new(0x1E, 0x1E, 0x1E),
            selection: Rgb::new(0x26, 0x4F, 0x78),
            scrollbar_track: Rgb::new(0x2D, 0x2D, 0x2D),
            scrollbar_thumb: Rgb::new(0x5A, 0x5A, 0x5A),
            scrollbar_hover: Rgb::new(0xCC, 0xCC, 0xCC),
            tab_active_bg: Rgb::new(0x3E, 0x3E, 0x42),
            tab_border: Rgb::new(0x5A, 0x5A, 0x5A),
            // VS Code's find-match hues over the Dark+ background.
            search_match: Rgb::new(0x61, 0x32, 0x14),
            search_active: Rgb::new(0x9E, 0x6A, 0x03),
            // `terminal.ansiBlue` brightened for a thin underline.
            link: Rgb::new(0x37, 0x94, 0xFF),
            bold_is_bright: true,
            pane_dim_pct: 0,
            palette: [
                Rgb::new(0x00, 0x00, 0x00), // black
                Rgb::new(0xCD, 0x31, 0x31), // red
                Rgb::new(0x0D, 0xBC, 0x79), // green
                Rgb::new(0xE5, 0xE5, 0x10), // yellow
                Rgb::new(0x24, 0x72, 0xC8), // blue
                Rgb::new(0xBC, 0x3F, 0xBC), // magenta
                Rgb::new(0x11, 0xA8, 0xCD), // cyan
                Rgb::new(0xE5, 0xE5, 0xE5), // white
                Rgb::new(0x66, 0x66, 0x66), // bright black
                Rgb::new(0xF1, 0x4C, 0x4C), // bright red
                Rgb::new(0x23, 0xD1, 0x8B), // bright green
                Rgb::new(0xF5, 0xF5, 0x43), // bright yellow
                Rgb::new(0x3B, 0x8E, 0xEA), // bright blue
                Rgb::new(0xD6, 0x70, 0xD6), // bright magenta
                Rgb::new(0x29, 0xB8, 0xDB), // bright cyan
                Rgb::new(0xE5, 0xE5, 0xE5), // bright white
            ],
        }
    }

    /// Tokyo Night: dark blue-grey background with high-contrast foreground.
    /// Default theme.
    pub const fn tokyo_night() -> Self {
        Self {
            name: "tokyo-night",
            label: "Tokyo Night",
            foreground: Rgb::new(0xC0, 0xCA, 0xF5),
            background: Rgb::new(0x1A, 0x1B, 0x26),
            selection: Rgb::new(0x33, 0x46, 0x7C),
            scrollbar_track: Rgb::new(0x1F, 0x23, 0x35),
            scrollbar_thumb: Rgb::new(0x41, 0x48, 0x68),
            scrollbar_hover: Rgb::new(0xC0, 0xCA, 0xF5),
            tab_active_bg: Rgb::new(0x29, 0x2E, 0x42),
            tab_border: Rgb::new(0x41, 0x48, 0x68),
            // Warm blends of the palette yellow that stay readable under
            // the light foreground.
            search_match: Rgb::new(0x4E, 0x3F, 0x28),
            search_active: Rgb::new(0x8F, 0x6F, 0x3D),
            // Palette blue, the theme's own hyperlink hue.
            link: Rgb::new(0x7A, 0xA2, 0xF7),
            bold_is_bright: true,
            pane_dim_pct: 0,
            palette: [
                Rgb::new(0x15, 0x16, 0x1E), // black
                Rgb::new(0xF7, 0x76, 0x8E), // red
                Rgb::new(0x9E, 0xCE, 0x6A), // green
                Rgb::new(0xE0, 0xAF, 0x68), // yellow
                Rgb::new(0x7A, 0xA2, 0xF7), // blue
                Rgb::new(0xBB, 0x9A, 0xF7), // magenta
                Rgb::new(0x7D, 0xCF, 0xFF), // cyan
                Rgb::new(0xA9, 0xB1, 0xD6), // white
                Rgb::new(0x41, 0x48, 0x68), // bright black
                Rgb::new(0xF7, 0x76, 0x8E), // bright red
                Rgb::new(0x9E, 0xCE, 0x6A), // bright green
                Rgb::new(0xE0, 0xAF, 0x68), // bright yellow
                Rgb::new(0x7A, 0xA2, 0xF7), // bright blue
                Rgb::new(0xBB, 0x9A, 0xF7), // bright magenta
                Rgb::new(0x7D, 0xCF, 0xFF), // bright cyan
                Rgb::new(0xC0, 0xCA, 0xF5), // bright white
            ],
        }
    }

    /// Previous built-in colors (Tomorrow Night), kept for fallback/tests.
    pub const fn tomorrow_night() -> Self {
        Self {
            name: "tomorrow-night",
            label: "Tomorrow Night",
            foreground: Rgb::new(0xC5, 0xC8, 0xC6),
            background: Rgb::new(0x1D, 0x1F, 0x21),
            selection: Rgb::new(0x37, 0x3B, 0x41),
            scrollbar_track: Rgb::new(0x28, 0x2A, 0x2E),
            scrollbar_thumb: Rgb::new(0x96, 0x98, 0x96),
            scrollbar_hover: Rgb::new(0xC5, 0xC8, 0xC6),
            tab_active_bg: Rgb::new(0x37, 0x3B, 0x41),
            tab_border: Rgb::new(0x5A, 0x5E, 0x5E),
            search_match: Rgb::new(0x4A, 0x42, 0x32),
            search_active: Rgb::new(0x8F, 0x74, 0x40),
            // Palette blue, as in the other themes.
            link: Rgb::new(0x81, 0xA2, 0xBE),
            bold_is_bright: true,
            pane_dim_pct: 0,
            palette: [
                Rgb::new(0x1D, 0x1F, 0x21),
                Rgb::new(0xCC, 0x66, 0x66),
                Rgb::new(0xB5, 0xBD, 0x68),
                Rgb::new(0xF0, 0xC6, 0x74),
                Rgb::new(0x81, 0xA2, 0xBE),
                Rgb::new(0xB2, 0x94, 0xBB),
                Rgb::new(0x8A, 0xBE, 0xB7),
                Rgb::new(0xC5, 0xC8, 0xC6),
                Rgb::new(0x96, 0x98, 0x96),
                Rgb::new(0xCC, 0x66, 0x66),
                Rgb::new(0xB5, 0xBD, 0x68),
                Rgb::new(0xF0, 0xC6, 0x74),
                Rgb::new(0x81, 0xA2, 0xBE),
                Rgb::new(0xB2, 0x94, 0xBB),
                Rgb::new(0x8A, 0xBE, 0xB7),
                Rgb::new(0xFF, 0xFF, 0xFF),
            ],
        }
    }

    /// Neovim 0.10+ default dark colorscheme (`NvimDark*` / `NvimLight*`
    /// palette from `src/nvim/highlight_group.c`).
    pub const fn neovim() -> Self {
        Self {
            name: "neovim",
            label: "Neovim",
            foreground: Rgb::new(0xE0, 0xE2, 0xEA), // NvimLightGrey2
            background: Rgb::new(0x14, 0x16, 0x1B), // NvimDarkGrey2
            selection: Rgb::new(0x4F, 0x52, 0x58),  // NvimDarkGrey4 (Visual)
            scrollbar_track: Rgb::new(0x2C, 0x2E, 0x33), // NvimDarkGrey3 (Pmenu)
            scrollbar_thumb: Rgb::new(0x4F, 0x52, 0x58), // NvimDarkGrey4 (PmenuThumb)
            scrollbar_hover: Rgb::new(0xE0, 0xE2, 0xEA), // NvimLightGrey2
            tab_active_bg: Rgb::new(0x2C, 0x2E, 0x33), // NvimDarkGrey3 (CursorLine)
            tab_border: Rgb::new(0x4F, 0x52, 0x58), // NvimDarkGrey4 (LineNr)
            // Muted NvimDarkYellow for secondary matches, exact NvimDarkYellow
            // (`Search` bg) for the current match so light foreground stays legible.
            search_match: Rgb::new(0x45, 0x37, 0x08),
            search_active: Rgb::new(0x6B, 0x53, 0x00), // NvimDarkYellow
            link: Rgb::new(0xA6, 0xDB, 0xFF),          // NvimLightBlue
            bold_is_bright: true,
            pane_dim_pct: 0,
            palette: [
                Rgb::new(0x07, 0x08, 0x0D), // black (NvimDarkGrey1)
                Rgb::new(0xFF, 0xC0, 0xB9), // red (NvimLightRed)
                Rgb::new(0xB3, 0xF6, 0xC0), // green (NvimLightGreen)
                Rgb::new(0xFC, 0xE0, 0x94), // yellow (NvimLightYellow)
                Rgb::new(0xA6, 0xDB, 0xFF), // blue (NvimLightBlue)
                Rgb::new(0xFF, 0xCA, 0xFF), // magenta (NvimLightMagenta)
                Rgb::new(0x8C, 0xF8, 0xF7), // cyan (NvimLightCyan)
                Rgb::new(0xC4, 0xC6, 0xCD), // white (NvimLightGrey3)
                Rgb::new(0x4F, 0x52, 0x58), // bright black (NvimDarkGrey4)
                Rgb::new(0xFF, 0xC0, 0xB9), // bright red (NvimLightRed)
                Rgb::new(0xB3, 0xF6, 0xC0), // bright green (NvimLightGreen)
                Rgb::new(0xFC, 0xE0, 0x94), // bright yellow (NvimLightYellow)
                Rgb::new(0xA6, 0xDB, 0xFF), // bright blue (NvimLightBlue)
                Rgb::new(0xFF, 0xCA, 0xFF), // bright magenta (NvimLightMagenta)
                Rgb::new(0x8C, 0xF8, 0xF7), // bright cyan (NvimLightCyan)
                Rgb::new(0xEE, 0xF1, 0xF8), // bright white (NvimLightGrey1)
            ],
        }
    }

    /// Classic iTerm2 `Dark Background` preset (`plists/ColorPresets.plist`),
    /// with true-black background and standard ANSI colors. Selection uses a
    /// dark blue fill so unselected foreground text stays legible without
    /// recoloring.
    pub const fn iterm() -> Self {
        Self {
            name: "iterm",
            label: "iTerm",
            foreground: Rgb::new(0xBB, 0xBB, 0xBB),
            background: Rgb::new(0x00, 0x00, 0x00),
            selection: Rgb::new(0x2B, 0x4C, 0x7E),
            scrollbar_track: Rgb::new(0x1A, 0x1A, 0x1A),
            scrollbar_thumb: Rgb::new(0x55, 0x55, 0x55),
            scrollbar_hover: Rgb::new(0xBB, 0xBB, 0xBB),
            tab_active_bg: Rgb::new(0x26, 0x26, 0x26),
            tab_border: Rgb::new(0x55, 0x55, 0x55),
            search_match: Rgb::new(0x52, 0x42, 0x00),
            search_active: Rgb::new(0x85, 0x68, 0x00),
            link: Rgb::new(0x55, 0x99, 0xFF),
            bold_is_bright: true,
            pane_dim_pct: 0,
            palette: [
                Rgb::new(0x00, 0x00, 0x00), // black
                Rgb::new(0xBB, 0x00, 0x00), // red
                Rgb::new(0x00, 0xBB, 0x00), // green
                Rgb::new(0xBB, 0xBB, 0x00), // yellow
                Rgb::new(0x00, 0x00, 0xBB), // blue
                Rgb::new(0xBB, 0x00, 0xBB), // magenta
                Rgb::new(0x00, 0xBB, 0xBB), // cyan
                Rgb::new(0xBB, 0xBB, 0xBB), // white
                Rgb::new(0x55, 0x55, 0x55), // bright black
                Rgb::new(0xFF, 0x55, 0x55), // bright red
                Rgb::new(0x55, 0xFF, 0x55), // bright green
                Rgb::new(0xFF, 0xFF, 0x55), // bright yellow
                Rgb::new(0x55, 0x55, 0xFF), // bright blue
                Rgb::new(0xFF, 0x55, 0xFF), // bright magenta
                Rgb::new(0x55, 0xFF, 0xFF), // bright cyan
                Rgb::new(0xFF, 0xFF, 0xFF), // bright white
            ],
        }
    }

    /// Look up a theme by name. Used by `--theme` / config lookup.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "tokyo-night" | "tokyo_night" | "default" => Some(Self::tokyo_night()),
            "vscode" | "dark-plus" | "dark_plus" => Some(Self::vscode()),
            "tomorrow-night" | "tomorrow_night" => Some(Self::tomorrow_night()),
            "neovim" | "nvim" | "neovim-dark" | "nvim-dark" => Some(Self::neovim()),
            "iterm" | "iterm2" | "iterm-dark" | "iterm2-dark" => Some(Self::iterm()),
            _ => None,
        }
    }

    /// Return this theme dimmed by `dim` (`0.0..=1.0`, rounded to whole
    /// percent): see [`Theme::pane_dim_pct`].
    pub fn with_pane_dim(mut self, dim: f32) -> Self {
        self.pane_dim_pct = if dim.is_finite() {
            (dim.clamp(0.0, 1.0) * 100.0).round() as u8
        } else {
            0
        };
        self
    }
    /// Blend `color` toward the background by [`Theme::pane_dim_pct`].
    pub fn tint(&self, color: Rgb) -> Rgb {
        let pct = u32::from(self.pane_dim_pct.min(100));
        if pct == 0 {
            return color;
        }
        let mix = |from: u8, to: u8| {
            ((u32::from(from) * (100 - pct) + u32::from(to) * pct + 50) / 100) as u8
        };
        Rgb::new(
            mix(color.r, self.background.r),
            mix(color.g, self.background.g),
            mix(color.b, self.background.b),
        )
    }
    /// Return this theme with `bold_is_bright` set to `bold_is_bright`.
    pub const fn with_bold_is_bright(mut self, bold_is_bright: bool) -> Self {
        self.bold_is_bright = bold_is_bright;
        self
    }

    /// Resolve the active theme from an optional CLI `--theme` override and
    /// `[theme]` config. `--theme` overrides only the color scheme;
    /// `config.bold_is_bright` applies in either case.
    pub fn resolve(cli_override: Option<Self>, config: &crate::config::ThemeConfig) -> Self {
        cli_override
            .or_else(|| Self::from_name(&config.name))
            .unwrap_or_default()
            .with_bold_is_bright(config.bold_is_bright)
    }

    const ALL: [Self; 5] = [
        Self::tokyo_night(),
        Self::vscode(),
        Self::tomorrow_night(),
        Self::neovim(),
        Self::iterm(),
    ];

    /// All built-in themes in canonical display order (used by Settings, the
    /// native menu bar, and `--list-themes`).
    pub const fn all() -> &'static [Self] {
        &Self::ALL
    }

    pub fn ansi(&self, index: u8) -> Rgb {
        if (index as usize) < self.palette.len() {
            self.palette[index as usize]
        } else {
            self.foreground
        }
    }

    /// Resolve an xterm 256-color index: `0..16` come from this theme's ANSI
    /// palette, `16..232` from the 6×6×6 color cube, and `232..=255` from
    /// the 24-step grayscale ramp.
    pub fn palette_color(&self, idx: u8) -> Rgb {
        if idx < 16 {
            self.ansi(idx)
        } else {
            EXTENDED_PALETTE[(idx - 16) as usize]
        }
    }

    /// One-way bridge for egui chrome (tab bar, scrollbar, dialogs).
    /// Terminal cells keep using glyphon/cosmic-text; only egui widgets
    /// read through this.
    pub fn to_egui_visuals(self) -> egui::Visuals {
        let mut visuals = egui::Visuals::dark();
        visuals.window_fill = self.background.as_egui_color();
        visuals.panel_fill = self.background.as_egui_color();
        visuals.faint_bg_color = self.scrollbar_track.as_egui_color();
        visuals.extreme_bg_color = self.background.as_egui_color();
        visuals.code_bg_color = self.background.as_egui_color();
        visuals.override_text_color = Some(self.foreground.as_egui_color());
        visuals.selection.bg_fill = self.selection.as_egui_color();
        visuals.selection.stroke.color = self.foreground.as_egui_color();
        visuals
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::tokyo_night()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ansi_falls_back_to_foreground() {
        let theme = Theme::vscode();
        assert_eq!(theme.ansi(1), theme.palette[1]);
        assert_eq!(theme.ansi(200), theme.foreground);
    }

    #[test]
    fn linear_conversion_matches_srgb_transfer_function() {
        assert_eq!(Rgb::new(0, 0, 0).as_linear_f32_array(), [0.0, 0.0, 0.0]);
        assert_eq!(
            Rgb::new(255, 255, 255).as_linear_f32_array(),
            [1.0, 1.0, 1.0]
        );
        // #1E1E1E: naive sRGB 0.118 would render ~9x too bright without
        // conversion; linear must be ~0.013.
        let [r, g, b] = Rgb::new(0x1E, 0x1E, 0x1E).as_linear_f32_array();
        assert!((r - 0.013).abs() < 0.002, "r={r}");
        assert!((g - 0.013).abs() < 0.002, "g={g}");
        assert!((b - 0.013).abs() < 0.002, "b={b}");
        // The table must reproduce the former per-call `powf` conversion
        // bit for bit, for every channel value and in every channel slot.
        fn reference(c: f32) -> f32 {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        for byte in 0..=255_u8 {
            let expected = reference(byte as f32 / 255.0).to_bits();
            let linear = Rgb::new(byte, byte, byte).as_linear_f32_array();
            assert_eq!(linear.map(f32::to_bits), [expected; 3], "byte {byte}");
        }
        // Each slot reads its own channel.
        let mixed = Rgb::new(1, 128, 254).as_linear_f32_array();
        assert_eq!(
            mixed.map(f32::to_bits),
            [1.0_f32, 128.0, 254.0].map(|c| reference(c / 255.0).to_bits())
        );
    }

    #[test]
    fn vscode_matches_upstream_dark_defaults() {
        let theme = Theme::vscode();
        assert_eq!(theme.foreground, Rgb::new(0xCC, 0xCC, 0xCC));
        assert_eq!(theme.background, Rgb::new(0x1E, 0x1E, 0x1E));
        assert_eq!(theme.palette[0], Rgb::new(0x00, 0x00, 0x00));
        assert_eq!(theme.palette[1], Rgb::new(0xCD, 0x31, 0x31));
        assert_eq!(theme.palette[2], Rgb::new(0x0D, 0xBC, 0x79));
        assert_eq!(theme.palette[9], Rgb::new(0xF1, 0x4C, 0x4C));
    }

    #[test]
    fn search_highlights_stand_out_from_background() {
        for theme in Theme::all() {
            assert_ne!(theme.search_match, theme.background, "{}", theme.name);
            assert_ne!(theme.search_active, theme.background, "{}", theme.name);
            assert_ne!(theme.search_match, theme.search_active, "{}", theme.name);
            assert_ne!(theme.link, theme.background, "{}", theme.name);
        }
    }

    #[test]
    fn default_is_tokyo_night() {
        assert_eq!(Theme::default(), Theme::tokyo_night());
    }

    #[test]
    fn neovim_matches_upstream_dark_defaults() {
        let theme = Theme::neovim();
        assert_eq!(theme.foreground, Rgb::new(0xE0, 0xE2, 0xEA));
        assert_eq!(theme.background, Rgb::new(0x14, 0x16, 0x1B));
        assert_eq!(theme.selection, Rgb::new(0x4F, 0x52, 0x58));
        assert_eq!(theme.palette[0], Rgb::new(0x07, 0x08, 0x0D));
        assert_eq!(theme.palette[2], Rgb::new(0xB3, 0xF6, 0xC0));
        assert_eq!(theme.palette[6], Rgb::new(0x8C, 0xF8, 0xF7));
        assert_eq!(theme.palette[15], Rgb::new(0xEE, 0xF1, 0xF8));
        assert!(theme.bold_is_bright);
    }

    #[test]
    fn iterm_matches_upstream_defaults() {
        let iterm = Theme::iterm();
        assert_eq!(iterm.foreground, Rgb::new(0xBB, 0xBB, 0xBB));
        assert_eq!(iterm.background, Rgb::new(0x00, 0x00, 0x00));
        assert_eq!(iterm.palette[1], Rgb::new(0xBB, 0x00, 0x00));
        assert_eq!(iterm.palette[2], Rgb::new(0x00, 0xBB, 0x00));
        assert_eq!(iterm.palette[12], Rgb::new(0x55, 0x55, 0xFF));
        assert_eq!(iterm.palette[15], Rgb::new(0xFF, 0xFF, 0xFF));
        assert!(iterm.bold_is_bright);
    }

    #[test]
    fn all_themes_default_bold_is_bright_and_resolve_respects_config() {
        let default_cfg = crate::config::ThemeConfig::default();
        assert!(default_cfg.bold_is_bright);
        for theme in Theme::all() {
            assert_eq!(
                theme.bold_is_bright, default_cfg.bold_is_bright,
                "{} matches default bold_is_bright",
                theme.name
            );
            let toggled = theme.with_bold_is_bright(false);
            assert!(!toggled.bold_is_bright);
            assert_eq!(toggled.with_bold_is_bright(true), *theme);
        }

        let cfg = crate::config::ThemeConfig {
            name: "vscode".to_string(),
            bold_is_bright: false,
        };
        assert_eq!(
            Theme::resolve(None, &cfg),
            Theme::vscode().with_bold_is_bright(false)
        );
        assert_eq!(
            Theme::resolve(Some(Theme::iterm()), &cfg),
            Theme::iterm().with_bold_is_bright(false)
        );
        let unknown = crate::config::ThemeConfig {
            name: "solarized".to_string(),
            bold_is_bright: false,
        };
        assert_eq!(
            Theme::resolve(None, &unknown),
            Theme::default().with_bold_is_bright(false)
        );
    }

    #[test]
    fn all_themes_have_unique_names_labels_and_round_trip_from_name() {
        let mut names = std::collections::HashSet::new();
        for theme in Theme::all() {
            assert!(!theme.name.is_empty());
            assert!(!theme.label.is_empty());
            assert!(names.insert(theme.name), "duplicate theme {}", theme.name);
            assert_eq!(Theme::from_name(theme.name), Some(*theme));
        }
        assert_eq!(Theme::all()[0], Theme::default());
    }

    #[test]
    fn from_name_resolves_builtins() {
        assert_eq!(Theme::from_name("vscode"), Some(Theme::vscode()));
        assert_eq!(Theme::from_name("default"), Some(Theme::tokyo_night()));
        assert_eq!(Theme::from_name("tokyo-night"), Some(Theme::tokyo_night()));
        assert_eq!(
            Theme::from_name("tomorrow-night"),
            Some(Theme::tomorrow_night())
        );
        assert_eq!(Theme::from_name("neovim"), Some(Theme::neovim()));
        assert_eq!(Theme::from_name("nvim"), Some(Theme::neovim()));
        assert_eq!(Theme::from_name("iterm"), Some(Theme::iterm()));
        assert_eq!(Theme::from_name("iterm2"), Some(Theme::iterm()));
        assert_eq!(Theme::from_name("nope"), None);
    }

    #[test]
    fn color_size_and_resolution_follow_theme_for_default_and_ansi_only() {
        assert_eq!(std::mem::size_of::<Color>(), 4);
        assert_eq!(std::mem::size_of::<Option<Color>>(), 4);

        let a = Theme::tokyo_night();
        let b = Theme::vscode();

        assert_eq!(Color::Default.resolve_fg(&a), a.foreground);
        assert_eq!(Color::Default.resolve_bg(&a), a.background);
        assert_eq!(Color::Default.resolve_fg(&b), b.foreground);
        assert_eq!(Color::Default.resolve_bg(&b), b.background);

        for idx in 0..16_u8 {
            assert_eq!(Color::Indexed(idx).resolve_fg(&a), a.ansi(idx));
            assert_eq!(Color::Indexed(idx).resolve_bg(&b), b.ansi(idx));
        }

        // Fixed 6×6×6 cube and grayscale ramp are theme-independent.
        assert_eq!(Color::Indexed(16).resolve_fg(&a), Rgb::new(0, 0, 0));
        assert_eq!(Color::Indexed(196).resolve_fg(&a), Rgb::new(255, 0, 0));
        assert_eq!(Color::Indexed(231).resolve_fg(&a), Rgb::new(255, 255, 255));
        assert_eq!(Color::Indexed(232).resolve_fg(&a), Rgb::new(8, 8, 8));
        assert_eq!(Color::Indexed(255).resolve_fg(&a), Rgb::new(238, 238, 238));
        for idx in 16..=255_u8 {
            assert_eq!(
                Color::Indexed(idx).resolve_fg(&a),
                Color::Indexed(idx).resolve_fg(&b),
                "index {idx}"
            );
        }

        // Truecolor stays exact across theme switches.
        let rgb = Rgb::new(10, 20, 30);
        assert_eq!(Color::Rgb(rgb).resolve_fg(&a), rgb);
        assert_eq!(Color::Rgb(rgb).resolve_bg(&b), rgb);
    }
}

#[cfg(test)]
mod dim_tests {
    use super::*;

    #[test]
    fn pane_dim_blends_every_resolved_color_toward_the_background() {
        let theme = Theme::default();
        let dim = theme.with_pane_dim(0.5);
        assert_eq!(dim.pane_dim_pct, 50);
        // Default, indexed and truecolor all dim; the background is a fixed point.
        let truecolor = Color::Rgb(Rgb::new(255, 255, 255));
        let bright = truecolor.resolve_fg(&theme);
        let dimmed = truecolor.resolve_fg(&dim);
        assert!(dimmed.r < bright.r || theme.background.r >= bright.r);
        assert_eq!(Color::Default.resolve_bg(&dim), theme.background);
        assert_ne!(Color::Default.resolve_fg(&dim), theme.foreground);
        assert_ne!(
            Color::Indexed(1).resolve_fg(&dim),
            Color::Indexed(1).resolve_fg(&theme)
        );
        // Zero is the identity and extremes saturate.
        assert_eq!(theme.with_pane_dim(0.0), theme);
        assert_eq!(theme.with_pane_dim(f32::NAN), theme);
        assert_eq!(theme.with_pane_dim(9.0).pane_dim_pct, 100);
        assert_eq!(
            Color::Default.resolve_fg(&theme.with_pane_dim(1.0)),
            theme.background
        );
    }
}
