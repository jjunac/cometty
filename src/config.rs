//! Centralized user configuration (TOML file + defaults).
//!
//! All user-tunable values live here, and the Settings panel only edits
//! [`Config`]. Each section struct derives [`Settings`]: its `#[setting]`
//! field attributes are the single source of defaults, ranges, picker
//! options, labels, and hints for the Settings panel and for load-time
//! repair (see [`crate::settings_meta`]). Defaults preserve the historical
//! hardcoded behavior. Precedence: `defaults < file < CLI flags`
//! (`--theme`, `--config`).

use std::path::PathBuf;
use std::time::Duration;

use cometty_macros::{Settings, SettingsSections};
use serde::{Deserialize, Serialize};

use crate::settings_meta::{Phase, SanitizeSections};

// --- sections ---

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
pub struct ThemeConfig {
    #[setting(label = "Color theme", custom = ThemeName, default = "tokyo-night")]
    pub name: String,
    #[setting(
        label = "Brighten bold ANSI colors",
        hint = "Draw bold text with standard ANSI foreground colors (0–7) \
                using their bright counterparts (8–15).",
        default = true
    )]
    pub bold_is_bright: bool,
}

/// Accepted bounds for font size in logical points (Settings UI + zoom).
pub const MIN_FONT_SIZE: f32 = 6.0;
pub const MAX_FONT_SIZE: f32 = 72.0;
/// Increment applied per keyboard/menu zoom step (logical points).
pub const FONT_ZOOM_STEP: f32 = 1.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
pub struct FontConfig {
    #[setting(
        label = "Family",
        choice = ["monospace", "sans", "serif", "cursive", "fantasy"],
        free,
        default = "monospace"
    )]
    pub family: String,
    #[setting(label = "Size", range = MIN_FONT_SIZE..=MAX_FONT_SIZE, default = 14.0)]
    pub size: f32,
    #[setting(label = "Line height factor", range = 0.5..=3.0, default = 1.25)]
    pub line_height_factor: f32,
    #[setting(
        label = "Cell width factor",
        group = "Advanced",
        range = 0.3..=1.5,
        default = 0.602
    )]
    pub cell_width_factor: f32,
    #[setting(
        label = "Underline factor",
        group = "Advanced",
        range = 0.0..=0.5,
        default = 0.07
    )]
    pub underline_factor: f32,
}

/// When closing a tab, window, or the app prompts for confirmation.
///
/// Single source of truth for config defaults, sanitization, Settings UI
/// options, runtime gating, and the macOS termination hook.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConfirmCloseMode {
    /// Prompt only when a non-excluded foreground process would be terminated.
    #[default]
    Running,
    /// Prompt before closing any tab, window, or quitting with open tabs.
    Always,
    /// Close tabs and quit immediately without prompting.
    Never,
}

impl ConfirmCloseMode {
    pub const ALL: [Self; 3] = [Self::Running, Self::Always, Self::Never];
    /// Config spellings of [`Self::ALL`], in the same order.
    pub const NAMES: [&str; 3] = [
        Self::ALL[0].as_str(),
        Self::ALL[1].as_str(),
        Self::ALL[2].as_str(),
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Always => "always",
            Self::Never => "never",
        }
    }

    pub fn from_config(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "always" => Self::Always,
            "never" => Self::Never,
            _ => Self::Running,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
#[settings(intro = "Size resizes the live window.")]
pub struct WindowConfig {
    #[setting(label = "Title", non_empty, default = "cometty")]
    pub title: String,
    #[setting(label = "Width", range = 100..=10_000, default = 800)]
    pub width: u32,
    #[setting(label = "Height", range = 100..=10_000, default = 600)]
    pub height: u32,
    /// Close confirmation policy: `"running"` (default), `"always"`, or `"never"`.
    #[setting(
        label = "Confirm close",
        choice = ConfirmCloseMode::NAMES,
        hint = "Ask before closing tabs or quitting: \"running\" prompts only \
                when a foreground process not on the exclusion list would be terminated.",
        default = ConfirmCloseMode::Running.as_str()
    )]
    pub confirm_close: String,
    /// Exact executable names whose foreground jobs don't trigger the
    /// `"running"` close confirmation. `"always"` ignores this list.
    #[setting(
        label = "Don't confirm for",
        custom = StringList,
        hint = "Exact executable names that don't trigger confirmation in Running mode. \
                Always ignores this list.",
        default = ["ssh", "mosh", "mosh-client", "et", "tmux", "screen"].map(String::from).to_vec()
    )]
    pub confirm_close_exclude: Vec<String>,
}

impl WindowConfig {
    pub fn confirm_close_mode(&self) -> ConfirmCloseMode {
        ConfirmCloseMode::from_config(&self.confirm_close)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
#[settings(
    intro = "Scrollback and dimensions apply live; running shells keep going. \
             Oldest history is evicted at either cap; wide tabs may retain \
             fewer lines. Zero disables history."
)]
pub struct TerminalConfig {
    #[setting(label = "Scrollback lines", range = 0..=1_000_000, default = 10_000)]
    pub scrollback_lines: usize,
    /// Per-tab retained history storage, including capacities and cluster tails.
    #[setting(
        label = "History bytes / tab",
        range = 0..=1024 * 1024 * 1024,
        default = 128 * 1024 * 1024
    )]
    pub scrollback_bytes: usize,
    /// Live cells per buffer, in addition to the per-axis and PTY limits.
    #[setting(
        label = "Max cells / live buffer",
        range = 1..=1024 * 1024,
        default = 1024 * 1024
    )]
    pub max_cells: usize,
    #[setting(label = "Min / max dims", custom = DimPair, pair = max_dim, default = 1)]
    pub min_dim: usize,
    /// Edited with `min_dim` (one paired row).
    #[setting(skip, default = 1024)]
    pub max_dim: usize,
    #[setting(label = "Tab stop", range = 1..=64, default = 8)]
    pub tab_stop: usize,
    #[setting(label = "Max title chars", range = 1..=4096, default = 256)]
    pub max_title_chars: usize,
    /// Left-gutter `OSC 133` prompt exit-status indicators: `"all"` (succeeded,
    /// failed, and running), `"errors"` (failed commands only), or `"off"`
    /// (hide indicators and remove the gutter).
    #[setting(
        label = "Prompt exit indicators",
        choice = ["all", "errors", "off"],
        hint = "Show left-gutter bars for OSC 133 command status (green = 0, \
                red = error, blue = running). Hover for exit code or click to \
                select output.",
        default = "all"
    )]
    pub prompt_indicators: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
#[settings(intro = "Applies to new tabs; running sessions keep their shell.")]
pub struct ShellConfig {
    /// Empty = auto (`$SHELL` or `/bin/bash`, `COMSPEC` on Windows); bundled
    /// macOS launches start this default as a login shell.
    #[setting(label = "Shell (empty = $SHELL)", default = "")]
    pub shell: String,
    #[setting(label = "TERM", non_empty, default = "xterm-256color")]
    pub term: String,
    /// Empty = `$HOME` or `/`.
    #[setting(label = "Working dir (empty = $HOME)", default = "")]
    pub cwd: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
#[settings(intro = "Default shape and blinking apply to new tabs; blink timing is live.")]
pub struct CursorConfig {
    #[setting(label = "Blink ms", range = 1..=10_000, default = 530)]
    pub blink_ms: u64,
    /// Stop blinking this long after the last keyboard, IME or paste input;
    /// `0` blinks forever. Unfocused windows never blink.
    #[setting(
        label = "Stop blinking after ms (0 = never)",
        range = 0..=600_000,
        default = 10_000
    )]
    pub blink_timeout_ms: u64,
    /// `"block" | "underline" | "bar"` — initial DECSCUSR shape.
    #[setting(label = "Default shape", choice = ["block", "underline", "bar"], default = "block")]
    pub default_shape: String,
    #[setting(label = "Blinking by default", default = true)]
    pub default_blinking: bool,
    #[setting(
        label = "Underline factor",
        group = "Advanced",
        range = 0.0..=1.0,
        default = 0.14
    )]
    pub underline_factor: f32,
    #[setting(
        label = "Bar width factor",
        group = "Advanced",
        range = 0.05..=1.0,
        default = 0.3
    )]
    pub bar_width_factor: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
pub struct ScrollbarConfig {
    #[setting(label = "Track width", range = 2.0..=64.0, default = 10.0)]
    pub track_width: f32,
    #[setting(label = "Min thumb", range = 4.0..=200.0, default = 20.0)]
    pub min_thumb: f32,
    #[setting(label = "Pad", range = 0.0..=32.0, default = 2.0)]
    pub pad: f32,
    #[setting(label = "Fade delay ms", range = 0..=10_000, default = 800)]
    pub fade_delay_ms: u64,
    #[setting(label = "Fade speed", range = 0.1..=50.0, default = 5.0)]
    pub fade_speed: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
pub struct TabbarConfig {
    #[setting(label = "Height", range = 0.0..=200.0, default = 38.0)]
    pub height: f32,
    #[setting(label = "Min tab width", range = 10.0..=1000.0, default = 100.0)]
    pub min_tab_width: f32,
    #[setting(label = "Tab corner radius", range = 0..=24, default = 8)]
    pub corner_radius_tab: u8,
    #[setting(label = "Bar corner radius", range = 0..=24, default = 10)]
    pub corner_radius_bar: u8,
    /// Empty chrome before the tabs (after traffic lights) and after `+`.
    #[setting(label = "Inset X", range = 0.0..=200.0, default = 38.0)]
    pub inset_x: f32,
    #[setting(label = "Inset Y", range = 0.0..=200.0, default = 5.0)]
    pub inset_y: f32,
    #[setting(label = "Close reserve", range = 0.0..=200.0, default = 20.0)]
    pub close_reserve: f32,
    #[setting(label = "Shortcut reserve", range = 0.0..=200.0, default = 34.0)]
    pub shortcut_reserve: f32,
    #[setting(label = "Gap", range = 0.0..=200.0, default = 4.0)]
    pub gap: f32,
    #[setting(label = "Plus diameter", range = 8.0..=200.0, default = 28.0)]
    pub plus_diameter: f32,
    #[setting(label = "Plus gap", range = 0.0..=200.0, default = 8.0)]
    pub plus_gap: f32,
    #[setting(label = "Max label chars", range = 1..=256, default = 32)]
    pub max_label_chars: usize,
    /// Template for tab labels, interpolated per tab. Variables:
    /// `$title` (OSC 0/1/2), `$command` (foreground process), `$cwd`
    /// (`~`-shortened working directory), `$tab` (1-based index).
    /// `${name}` delimits a variable before more text; `$$` is a literal
    /// `$`; unknown `$name` stays literal. When every referenced variable
    /// is empty the label falls back to `Tab N`.
    #[setting(
        label = "Title format",
        trim,
        hint = "Variables: $title (shell OSC), $command (foreground process), \
                $cwd (working dir), $tab (index). All empty -> Tab N.",
        default = "$command | $cwd"
    )]
    pub title_format: String,
    /// While a job owns the terminal and has set its own OSC 0/1/2 title,
    /// show that title instead of `title_format`. At the prompt (or once
    /// the job exits) the template applies again.
    #[setting(label = "Show a running program's own title", default = true)]
    pub live_title: bool,
    /// Highlight for tabs that rang the bell, sent a notification, or whose
    /// program started waiting on the user / finished while unseen:
    /// `"pulse"` (a short animation, then a steady glow), `"static"`, or
    /// `"off"`.
    #[setting(
        label = "Attention",
        choice = ["pulse", "static", "off"],
        hint = "Unseen tabs glow when they ring the bell, send a notification, \
                or their program starts waiting on you or finishes.",
        default = "pulse"
    )]
    pub attention: String,
    /// Show a hover card with the tab's full title, running command, CPU usage,
    /// and RAM usage when hovering a tab in the tab bar or background popover.
    #[setting(
        label = "Show tab hover tooltip",
        hint = "Hover a tab in the tab bar or background tray to inspect its \
                full title, running command, CPU usage, and RAM usage.",
        default = true
    )]
    pub hover_tooltip: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
pub struct SelectionConfig {
    #[setting(label = "Double-click ms", range = 0..=5000, default = 400)]
    pub double_click_ms: u64,
    /// Match-words regex for double-click selection (default
    /// [`DEFAULT_WORD_REGEX`], a shell-token pattern). Invalid or empty
    /// patterns fall back to the default at runtime and are repaired on load.
    #[setting(
        label = "Word regex",
        custom = WordRegex,
        hint = "Match-words pattern for double-click (triple-click selects the \
                line; quadruple-click selects OSC 133 command output).",
        default = DEFAULT_WORD_REGEX
    )]
    pub word_regex: String,
    /// Deprecated: pre-regex extra word chars (default `"_"`). Loaded for
    /// migration but never saved (`skip_serializing`); a non-default value
    /// with a default (or legacy-default) `word_regex` is converted to
    /// `[A-Za-z0-9…]+` on load.
    #[serde(default, skip_serializing)]
    #[setting(skip, default = "")]
    pub word_extra_chars: String,
}

/// Default match-words pattern: a shell token. Unicode word characters plus
/// path/URL/flag punctuation, so paths with `:line:col`, URLs, emails,
/// `--flag=value`, versions and `host:port` select whole; the final class
/// drops a trailing `.`, `:` or `?` (sentence punctuation).
pub const DEFAULT_WORD_REGEX: &str = r"[\w\-./~:@+%#=?&]*[\w\-/~@+%#=&]";

/// Former default (ASCII alphanumerics + `_`). Saved configs holding exactly
/// this string are migrated to [`DEFAULT_WORD_REGEX`] on load.
const LEGACY_DEFAULT_WORD_REGEX: &str = "[A-Za-z0-9_]+";

/// Settings panel presets for `[selection] word_regex` as `(label, pattern)`.
/// The ASCII preset is spelled differently from
/// [`LEGACY_DEFAULT_WORD_REGEX`] so choosing it survives the load migration.
pub const WORD_REGEX_PRESETS: &[(&str, &str)] = &[
    ("Shell token", DEFAULT_WORD_REGEX),
    ("Path", r"[\w\-./~]+"),
    ("Unicode word", r"\w+"),
    ("ASCII word", "[[:alnum:]_]+"),
    (
        "Non-blank (stop at quotes/brackets)",
        r#"[^\s"'`()\[\]{}<>|,;│]*[^\s"'`()\[\]{}<>|,;│.:!?]"#,
    ),
];

struct CachedWordRegex {
    pattern: String,
    compiled: Option<regex::Regex>,
}

thread_local! {
    // One entry per calling thread, not an ever-growing cache of edits.
    // Shared by word selection and the settings validation indicator.
    static WORD_REGEX: std::cell::RefCell<Option<CachedWordRegex>> = const { std::cell::RefCell::new(None) };
}

static DEFAULT_COMPILED_WORD_REGEX: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| {
        regex::Regex::new(DEFAULT_WORD_REGEX).expect("default word regex compiles")
    });

/// Effective pattern: `pattern` when non-empty, else the default.
fn effective_word_pattern(pattern: &str) -> &str {
    if pattern.is_empty() {
        DEFAULT_WORD_REGEX
    } else {
        pattern
    }
}

/// Borrow the compiled effective `pattern` and its validation result.
/// Failed in-progress edits are cached too, and use the default matcher.
fn with_cached_word_regex<T>(pattern: &str, use_regex: impl FnOnce(&regex::Regex, bool) -> T) -> T {
    WORD_REGEX.with(|slot| {
        let mut cache = slot.borrow_mut();
        let pattern = effective_word_pattern(pattern);
        if cache.as_ref().is_none_or(|entry| entry.pattern != pattern) {
            *cache = Some(CachedWordRegex {
                pattern: pattern.to_owned(),
                compiled: regex::Regex::new(pattern).ok(),
            });
        }
        let entry = cache.as_ref().unwrap();
        use_regex(
            entry
                .compiled
                .as_ref()
                .unwrap_or(&DEFAULT_COMPILED_WORD_REGEX),
            entry.compiled.is_some(),
        )
    })
}

/// Whether `pattern` (empty = default) compiles, through the per-thread
/// cache so the Settings panel can check it every frame.
pub fn is_valid_word_regex(pattern: &str) -> bool {
    with_cached_word_regex(pattern, |_, valid| valid)
}

impl SelectionConfig {
    /// Borrow the compiled effective pattern and its validation result.
    /// Failed in-progress edits are cached too, and use the default matcher.
    pub fn with_word_regex<T>(&self, use_regex: impl FnOnce(&regex::Regex, bool) -> T) -> T {
        with_cached_word_regex(&self.word_regex, use_regex)
    }

    /// Inspection helper (perf bench); the panel uses [`is_valid_word_regex`].
    #[allow(dead_code)]
    pub fn word_regex_valid(&self) -> bool {
        is_valid_word_regex(&self.word_regex)
    }
}

/// Remove entries of `table` equal to `defaults`, recursing into sub-tables
/// and dropping those left empty.
fn prune_defaults(table: &mut toml::Table, defaults: &toml::Table) {
    table.retain(|key, value| match (value, defaults.get(key)) {
        (toml::Value::Table(sub), Some(toml::Value::Table(sub_defaults))) => {
            prune_defaults(sub, sub_defaults);
            !sub.is_empty()
        }
        (value, Some(default)) => value != default,
        (_, None) => true,
    });
}

/// Accepted range for `[log] buffer_lines` (also the settings panel's
/// drag range). The in-app buffer only ever holds this many entries.
pub const MIN_LOG_BUFFER_LINES: usize = 100;
pub const MAX_LOG_BUFFER_LINES: usize = 100_000;
/// Level other crates get in the default in-app filter: their warnings and
/// errors still reach the panel, their debug/trace noise does not.
pub const LOG_DEPS_LEVEL: &str = "warn";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
#[settings(intro = "Recorded in memory for the Logs window (Ctrl/Cmd+Shift+L or \
             Help > Logs…). The level applies to cometty's own logs; other \
             crates are held to warnings unless the filter below says \
             otherwise. Terminal output on stderr still follows RUST_LOG.")]
pub struct LogConfig {
    /// Most verbose level recorded for cometty's own logs (`off`..`trace`).
    /// Stderr output is independent (`RUST_LOG`).
    #[setting(
        label = "Record level",
        choice = ["off", "error", "warn", "info", "debug", "trace"],
        default = "debug"
    )]
    pub level: String,
    /// Raw `RUST_LOG`-style directives for the in-app buffer. Empty =
    /// `cometty=<level>,<LOG_DEPS_LEVEL>`, i.e. app logs at `level` plus
    /// dependency warnings. Set e.g. `cometty=debug,wgpu=debug,warn` to
    /// pull a dependency's detail into the panel.
    #[setting(
        label = "Filter",
        group = "Advanced",
        hint = "RUST_LOG syntax, e.g. cometty=debug,wgpu=debug,warn \
                (empty = cometty=<level>,warn)",
        default = ""
    )]
    pub filter: String,
    /// In-app buffer capacity in entries; oldest entries drop first.
    #[setting(
        label = "Buffer lines",
        group = "Advanced",
        range = MIN_LOG_BUFFER_LINES..=MAX_LOG_BUFFER_LINES,
        default = 1000
    )]
    pub buffer_lines: usize,
}

impl LogConfig {
    /// Directive string for the in-app buffer: [`Self::filter`] when set,
    /// else our crate at [`Self::level`] plus dependency warnings.
    pub fn filter_string(&self) -> String {
        let filter = self.filter.trim();
        if filter.is_empty() {
            format!("cometty={},{}", self.level, LOG_DEPS_LEVEL)
        } else {
            filter.to_string()
        }
    }
}

/// Default only off macOS: there Cmd is the app modifier, and Ctrl
/// combinations (readline forward-char, word selection, …) stay free for
/// the shell and TUIs.
const OFF_MACOS: bool = !cfg!(target_os = "macos");

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
pub struct InputConfig {
    #[setting(label = "Copy key", key, default = "c")]
    pub copy_key: String,
    #[setting(label = "Paste key", key, default = "v")]
    pub paste_key: String,
    #[setting(label = "New tab key", key, default = "t")]
    pub new_tab_key: String,
    /// Close the active tab (`Cmd+W` / `Ctrl+Shift+W`).
    #[setting(label = "Close tab key", key, default = "w")]
    pub close_tab_key: String,
    #[setting(label = "Search key", key, default = "f")]
    pub search_key: String,
    /// Park the active tab into the background tray (`Cmd+B` / `Ctrl+Shift+B`).
    #[setting(label = "Background key", key, default = "b")]
    pub background_key: String,
    /// Split the focused pane (`Cmd+D` right / `Cmd+Shift+D` down, or
    /// `Ctrl+Shift+D` right / `Ctrl+Shift+Alt+D` down).
    #[setting(label = "Split key", key, default = "d")]
    pub split_key: String,
    #[setting(label = "Copy on Ctrl+Shift", default = true)]
    pub copy_ctrl_shift: bool,
    #[setting(label = "Copy on Cmd/Super", default = true)]
    pub copy_super: bool,
    #[setting(label = "Paste on Ctrl+Shift", default = true)]
    pub paste_ctrl_shift: bool,
    #[setting(label = "Paste on Cmd/Super", default = true)]
    pub paste_super: bool,
    #[setting(label = "New tab on Ctrl", default = true)]
    pub new_tab_ctrl: bool,
    #[setting(label = "New tab on Cmd/Super", default = true)]
    pub new_tab_super: bool,
    /// `Ctrl+Shift+W` closes the active tab on keyboards without Cmd/Super
    /// (plain `Ctrl+W` stays free for the shell/vim).
    #[setting(label = "Close tab on Ctrl+Shift", default = true)]
    pub close_tab_ctrl_shift: bool,
    /// `Cmd+W` closes the active tab.
    #[setting(label = "Close tab on Cmd/Super", default = true)]
    pub close_tab_super: bool,
    /// Ctrl+F opens the find bar only off macOS; there Cmd+F is the terminal
    /// convention and Ctrl+F belongs to the shell (readline forward-char).
    #[setting(label = "Search on Ctrl", default = OFF_MACOS)]
    pub search_ctrl: bool,
    #[setting(label = "Search on Cmd/Super", default = true)]
    pub search_super: bool,
    /// `Ctrl++` / `Ctrl+=` / `Ctrl+-` / `Ctrl+0` font zoom (off by default on
    /// macOS where `Cmd` is the app modifier).
    #[setting(label = "Zoom on Ctrl", default = OFF_MACOS)]
    pub zoom_ctrl: bool,
    /// `Cmd++` / `Cmd+=` / `Cmd+-` / `Cmd+0` font zoom.
    #[setting(label = "Zoom on Cmd/Super", default = true)]
    pub zoom_super: bool,
    #[setting(label = "Tab switch on Ctrl", default = true)]
    pub tab_switch_ctrl: bool,
    #[setting(label = "Tab switch on Cmd/Super", default = true)]
    pub tab_switch_super: bool,
    /// `Ctrl+Shift+B` parks/unparks on keyboards without Cmd/Super.
    #[setting(label = "Background on Ctrl+Shift", default = true)]
    pub background_ctrl_shift: bool,
    /// `Cmd+B` parks/unparks the active foreground tab.
    #[setting(label = "Background on Cmd/Super", default = true)]
    pub background_super: bool,
    /// `Cmd+Shift+B` peeks the most recent background tab.
    #[setting(label = "Peek background on Cmd/Super+Shift", default = true)]
    pub peek_super_shift: bool,
    /// opt-in `Ctrl+Shift+Alt+B` peek fallback (off: many layouts use the
    /// Ctrl+Alt "AltGr" combination for text input).
    #[setting(label = "Peek on Ctrl+Shift+Alt", default = false)]
    pub peek_ctrl_shift_alt: bool,
    /// Pane shortcuts on `Cmd`: split (`Cmd+D`, `Cmd+Shift+D`), focus
    /// (`Cmd+Alt+Arrow`), resize (`Cmd+Ctrl+Arrow`), zoom
    /// (`Cmd+Shift+Enter`), and equalize (`Cmd+Shift+E`).
    #[setting(label = "Panes on Cmd/Super", default = true)]
    pub panes_super: bool,
    /// Pane shortcuts for keyboards without Cmd/Super: split
    /// (`Ctrl+Shift+D`, `Ctrl+Shift+Alt+D`), focus (`Alt+Shift+Arrow`),
    /// resize (`Ctrl+Alt+Shift+Arrow`), zoom (`Ctrl+Shift+Enter`), and
    /// equalize (`Ctrl+Shift+E`). Alt+Shift+Arrow is word selection in many
    /// TUIs; on macOS the Cmd set covers panes, so this stays opt-in there.
    #[setting(label = "Panes on Ctrl+Shift", default = OFF_MACOS)]
    pub panes_ctrl_shift: bool,
    #[setting(label = "Shift+PgUp/Dn scrolls", default = true)]
    pub shift_page_scroll: bool,
    /// `Cmd+Up/Down` (macOS) / `Super+Up/Down` (Linux) jump between `OSC 133` prompts.
    #[setting(label = "Prompt jump on Cmd/Super+Up/Down", default = true)]
    pub prompt_jump_super: bool,
    /// `Ctrl+Shift+Up/Down` jump between `OSC 133` prompts (off by default on
    /// macOS, where `Cmd+Up/Down` is the convention).
    #[setting(label = "Prompt jump on Ctrl+Shift+Up/Down", default = OFF_MACOS)]
    pub prompt_jump_ctrl_shift: bool,
    #[setting(label = "Lines per tick", range = 0.1..=100.0, default = 7.0)]
    pub lines_per_tick: f64,
    #[setting(label = "Pixel fallback line height", range = 1.0..=200.0, default = 20.0)]
    pub pixel_fallback_line_height: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
#[settings(
    intro = "Hold the open modifier to underline OSC 8 hyperlinks, detected \
             URLs (http, https, ftp, mailto, www., and local file://), and \
             existing local paths; click while holding it to open them. \
             Remote file:// hosts are refused, and executables or app \
             bundles are revealed in the file manager instead of launched."
)]
pub struct LinksConfig {
    /// Which modifier reveals link hints and opens them on click:
    /// `"auto"` (Cmd on macOS, Ctrl elsewhere), `"cmd"`, `"ctrl"`, `"alt"`,
    /// or `"none"` (hints and click-to-open disabled).
    #[setting(label = "Open modifier", choice = ["auto", "cmd", "ctrl", "alt", "none"], default = "auto")]
    pub open_modifier: String,
    /// When link underlines are painted: `"always"`, `"hover"`
    /// (only while the open modifier is held), or `"never"`.
    #[setting(label = "Underline", choice = ["always", "hover", "never"], default = "hover")]
    pub underline: String,
    /// Detect plain-text URLs (`https://…`, `www.…`, `mailto:…`, and
    /// `file://…` when `open_files` is enabled) in addition to `OSC 8`
    /// hyperlinks.
    #[setting(label = "Detect plain-text URLs", default = true)]
    pub detect_urls: bool,
    /// Allow opening local `file://` links and detected local paths.
    /// When `false`, local file links are refused and no filesystem probes run.
    #[setting(label = "Open local files and paths", default = true)]
    pub open_files: bool,
    /// Detect plain-text absolute and relative local paths against the tab's
    /// working directory (only active when `open_files` is `true`).
    #[setting(label = "Detect plain-text paths", enabled_if = open_files, default = true)]
    pub detect_paths: bool,
    /// Optional custom command template for opening local files/directories
    /// (empty = OS default opener). Supports `{path}`, `{line}`, and `{col}`.
    #[setting(
        label = "File opener (empty = OS default)",
        trim,
        enabled_if = open_files,
        hint = "Optional command template supporting {path}, {line}, {col} \
                (for example: code -g {path}:{line}:{col} or zed {path}:{line}:{col}).",
        default = ""
    )]
    pub file_opener: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
#[settings(
    intro = "OSC 52 lets terminal programs (tmux, nvim, …) read and write \
             the system clipboard. Writes are convenient; reads expose the \
             clipboard to any program, so they are opt-in."
)]
pub struct ClipboardConfig {
    /// `OSC 52` access: `"off"`, `"write"` (apps may set the clipboard),
    /// or `"read-write"` (apps may also read it back — privacy risk).
    #[setting(label = "OSC 52 access", choice = ["off", "write", "read-write"], default = "write")]
    pub osc52: String,
}

impl ClipboardConfig {
    pub fn allows_write(&self) -> bool {
        matches!(self.osc52.as_str(), "write" | "read-write")
    }

    pub fn allows_read(&self) -> bool {
        self.osc52 == "read-write"
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
#[settings(
    intro = "Quitting (Cmd+Q or the window close button) remembers the open \
             tabs, their working directories, the active tab, and the \
             window size and position for the next launch; \"scrollback\" \
             also brings back each tab's history. Closing every tab starts \
             fresh. Running programs are not restored; \"off\" also forgets \
             the saved session at quit."
)]
pub struct SessionConfig {
    /// What quitting remembers for the next launch: `"scrollback"` (tabs
    /// plus each tab's history and screen), `"tabs"` (tab order, working
    /// directories, active tab, window geometry), or `"off"`.
    #[setting(
        label = "Restore on launch",
        choice = ["scrollback", "tabs", "off"],
        default = "scrollback"
    )]
    pub restore: String,
}

impl SessionConfig {
    pub fn restores_tabs(&self) -> bool {
        matches!(self.restore.as_str(), "scrollback" | "tabs")
    }

    pub fn restores_scrollback(&self) -> bool {
        self.restore == "scrollback"
    }
}

/// Largest accepted `[panes] divider_width` in logical points.
pub const MAX_PANE_DIVIDER: f32 = 8.0;
/// Largest accepted `[panes] inactive_dim`.
pub const MAX_PANE_DIM: f32 = 0.8;
/// Largest accepted `[panes] resize_step` in cells.
pub const MAX_PANE_STEP: usize = 64;

/// Split-pane appearance and behavior. Shortcuts live in `[input]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
#[settings(
    intro = "Split, focus, resize, zoom, and equalize shortcuts are under \
             Input. Dragging a divider with the mouse also resizes panes."
)]
pub struct PanesConfig {
    /// Divider thickness between panes, in logical points (`0` = none;
    /// panes then touch and the focus border is the only separator).
    #[setting(label = "Divider width", range = 0.0..=MAX_PANE_DIVIDER, default = 1.0)]
    pub divider_width: f32,
    /// How much unfocused panes are dimmed, `0.0` (not at all) to `0.8`.
    #[setting(label = "Inactive dimming", range = 0.0..=MAX_PANE_DIM, default = 0.35)]
    pub inactive_dim: f32,
    /// Outline the focused pane with the theme's accent color.
    #[setting(label = "Outline the focused pane", default = true)]
    pub focus_border: bool,
    /// Cells moved per keyboard resize step.
    #[setting(label = "Resize step (cells)", range = 1..=MAX_PANE_STEP, default = 2)]
    pub resize_step: usize,
    /// A new split starts its shell in the focused pane's working directory
    /// (otherwise `[shell] cwd` applies).
    #[setting(label = "New splits inherit the working directory", default = true)]
    pub inherit_cwd: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Settings)]
#[serde(default)]
#[settings(
    intro = "Checks GitHub for new Cometty releases after launch and at the configured interval. \
             When running from the app bundle, a verified update is downloaded \
             in the background and installed only after you choose \
             \"Restart to update\"."
)]
pub struct UpdateConfig {
    /// Check GitHub for new releases at launch and periodically; in an `.app`
    /// bundle, also download and stage them for a confirmed restart.
    #[setting(label = "Check for updates automatically", default = true)]
    pub enabled: bool,
    #[setting(
        label = "Update check interval (hours)",
        hint = "Wait this long after a check finishes before checking again. \
                Changing the interval does not move an already scheduled check.",
        range = 1..=24,
        default = 1
    )]
    pub check_interval_hours: u64,
}

impl UpdateConfig {
    pub(crate) fn check_interval(&self) -> Duration {
        Duration::from_secs(self.check_interval_hours * 60 * 60)
    }
}

/// The whole config file. Field order is the Settings sidebar order; each
/// field becomes one [`SettingsSection`] variant.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, SettingsSections)]
#[serde(default)]
#[settings_sections(name = SettingsSection)]
pub struct Config {
    pub theme: ThemeConfig,
    pub font: FontConfig,
    pub window: WindowConfig,
    pub terminal: TerminalConfig,
    pub shell: ShellConfig,
    pub session: SessionConfig,
    pub cursor: CursorConfig,
    pub selection: SelectionConfig,
    pub scrollbar: ScrollbarConfig,
    #[section(title = "Tab bar")]
    pub tabbar: TabbarConfig,
    pub panes: PanesConfig,
    pub input: InputConfig,
    pub links: LinksConfig,
    pub clipboard: ClipboardConfig,
    #[section(variant = Logs)]
    pub log: LogConfig,
    #[section(variant = Updates)]
    pub update: UpdateConfig,
}

impl Config {
    /// Default config file location: `$HOME/.config/cometty/config.toml`.
    pub fn default_path() -> Option<PathBuf> {
        std::env::var("HOME")
            .ok()
            .map(|h| PathBuf::from(h).join(".config/cometty/config.toml"))
    }

    /// Load from the default path. Missing/unreadable file = defaults.
    pub fn load() -> Self {
        Self::default_path()
            .and_then(|p| Self::load_from_path(&p).ok())
            .unwrap_or_default()
    }

    pub fn load_from_path(path: &std::path::Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let cfg: Self = toml::from_str(&text)?;
        Ok(cfg.sanitized())
    }

    /// Atomically persist to `path` (temp file + rename). Creates parent
    /// directories as needed. Never writes invalid TOML: serialization of
    /// `Config` always succeeds, and callers sanitize before saving. Only
    /// values that differ from [`Config::default`] are written, so later
    /// default changes reach files that never overrode them.
    pub fn save_to_path(&self, path: &std::path::Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let text = self.overrides_toml()?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Persist to the default location (`$HOME/.config/cometty/config.toml`).
    #[allow(dead_code)]
    pub fn save(&self) -> anyhow::Result<()> {
        let path = Self::default_path()
            .ok_or_else(|| anyhow::anyhow!("no HOME set; cannot resolve config path"))?;
        self.save_to_path(&path)
    }

    /// TOML holding only the keys whose values differ from
    /// [`Config::default`]; sections left empty are dropped.
    fn overrides_toml(&self) -> anyhow::Result<String> {
        let toml::Value::Table(mut table) = toml::Value::try_from(self)? else {
            anyhow::bail!("config did not serialize to a TOML table");
        };
        if let toml::Value::Table(defaults) = toml::Value::try_from(Config::default())? {
            prune_defaults(&mut table, &defaults);
        }
        Ok(toml::to_string_pretty(&table)?)
    }

    /// Repair a loaded file so a bad value can't break layout: every
    /// section is clamped/normalized by its `#[setting]` annotations
    /// ([`Phase::Load`]).
    fn sanitized(mut self) -> Self {
        // Deprecated `word_extra_chars` migration: a non-empty legacy value
        // with a default `word_regex` becomes `[A-Za-z0-9…]+`. Runs before
        // regex validation so a migrated pattern is itself validated.
        if !self.selection.word_extra_chars.is_empty()
            && matches!(
                self.selection.word_regex.as_str(),
                DEFAULT_WORD_REGEX | LEGACY_DEFAULT_WORD_REGEX
            )
        {
            let legacy = self.selection.word_extra_chars.clone();
            if legacy != "_" {
                let mut class = String::from("A-Za-z0-9");
                for ch in legacy.chars() {
                    if matches!(ch, ']' | '\\' | '^' | '-') {
                        class.push('\\');
                    }
                    class.push(ch);
                }
                self.selection.word_regex = format!("[{class}]+");
            }
        }
        self.selection.word_extra_chars.clear();
        // Full-file saves froze the old default; move them to the new one.
        if self.selection.word_regex == LEGACY_DEFAULT_WORD_REGEX {
            self.selection.word_regex = DEFAULT_WORD_REGEX.to_owned();
        }
        self.visit_sections(&mut SanitizeSections(Phase::Load));
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_historical_hardcodes() {
        let c = Config::default();
        assert_eq!(c.theme.name, "tokyo-night");
        assert!(c.theme.bold_is_bright);
        assert_eq!(c.font.size, 14.0);
        assert_eq!(c.font.line_height_factor, 1.25);
        assert_eq!(c.font.cell_width_factor, 0.602);
        assert_eq!(c.window.title, "cometty");
        assert_eq!((c.window.width, c.window.height), (800, 600));
        assert_eq!(c.window.confirm_close, "running");
        assert_eq!(c.window.confirm_close_mode(), ConfirmCloseMode::Running);
        assert_eq!(c.terminal.scrollback_lines, 10_000);
        assert_eq!((c.terminal.min_dim, c.terminal.max_dim), (1, 1024));
        assert_eq!(c.terminal.tab_stop, 8);
        assert_eq!(c.shell.term, "xterm-256color");
        assert_eq!(c.cursor.blink_ms, 530);
        assert_eq!(c.cursor.blink_timeout_ms, 10_000);
        assert_eq!(c.scrollbar.track_width, 10.0);
        assert_eq!(c.scrollbar.min_thumb, 20.0);
        assert_eq!(c.scrollbar.pad, 2.0);
        assert_eq!(c.scrollbar.fade_delay_ms, 800);
        assert_eq!(c.scrollbar.fade_speed, 5.0);
        assert_eq!(c.tabbar.height, 38.0);
        assert_eq!(c.tabbar.min_tab_width, 100.0);
        assert_eq!(c.tabbar.inset_x, 38.0);
        assert_eq!(c.tabbar.title_format, "$command | $cwd");
        assert_eq!(c.selection.double_click_ms, 400);
        assert_eq!(c.selection.word_regex, DEFAULT_WORD_REGEX);
        assert!(c.selection.word_extra_chars.is_empty());
        assert_eq!(c.input.lines_per_tick, 7.0);
        assert_eq!(c.input.close_tab_key, "w");
        assert!(c.input.close_tab_ctrl_shift);
        assert!(c.input.close_tab_super);
        assert_eq!(c.input.search_key, "f");
        assert_eq!(c.input.search_ctrl, !cfg!(target_os = "macos"));
        assert!(c.input.search_super);
        assert_eq!(c.links.open_modifier, "auto");
        assert_eq!(c.links.underline, "hover");
        assert!(c.links.detect_urls);
        assert!(c.links.open_files);
        assert!(c.links.detect_paths);
        assert!(c.links.file_opener.is_empty());
        assert_eq!(c.clipboard.osc52, "write");
        assert!(c.clipboard.allows_write() && !c.clipboard.allows_read());
        assert_eq!(c.session.restore, "scrollback");
        assert!(c.session.restores_tabs() && c.session.restores_scrollback());
        assert_eq!(c.log.level, "debug");
        assert_eq!(c.log.filter, "");
        assert_eq!(c.log.buffer_lines, 1000);
        assert!(c.update.enabled);
    }

    #[test]
    fn partial_toml_fills_defaults() {
        let c: Config = toml::from_str(
            "[theme]\nname=\"vscode\"\n[font]\nsize=16.0\n[input]\ncopy_key=\"c\"\n",
        )
        .unwrap();
        assert_eq!(c.theme.name, "vscode");
        assert!(c.theme.bold_is_bright);
        assert_eq!(c.font.size, 16.0);
        assert_eq!(c.font.line_height_factor, 1.25);
        assert_eq!(c.window.title, "cometty");
        assert!(c.input.copy_ctrl_shift);
        assert_eq!(c.input.close_tab_key, "w");
        assert!(c.input.close_tab_ctrl_shift);
        assert!(c.input.close_tab_super);
    }

    #[test]
    fn theme_bold_is_bright_parses_and_round_trips() {
        let c: Config = toml::from_str("[theme]\nbold_is_bright = false\n").unwrap();
        assert_eq!(c.theme.name, "tokyo-night");
        assert!(!c.theme.bold_is_bright);
        let serialized = toml::to_string_pretty(&c).unwrap();
        let reloaded: Config = toml::from_str(&serialized).unwrap();
        assert_eq!(reloaded.theme, c.theme);
    }

    #[test]
    fn panes_defaults_parse_and_sanitize() {
        let d = Config::default().panes;
        assert_eq!(d.divider_width, 1.0);
        assert_eq!(d.inactive_dim, 0.35);
        assert!(d.focus_border && d.inherit_cwd);
        assert_eq!(d.resize_step, 2);
        let parsed: Config = toml::from_str(
            "[panes]\ndivider_width = 99.0\ninactive_dim = -3.0\nresize_step = 0\ninherit_cwd = false\n",
        )
        .unwrap();
        let p = parsed.sanitized().panes;
        assert_eq!(p.divider_width, MAX_PANE_DIVIDER);
        assert_eq!(p.inactive_dim, 0.0);
        assert_eq!(p.resize_step, 1);
        assert!(!p.inherit_cwd);
        let nan: Config = toml::from_str(
            "[panes]\ndivider_width = nan\ninactive_dim = inf\nresize_step = 9999\n",
        )
        .unwrap();
        let p = nan.sanitized().panes;
        assert_eq!(p.divider_width, 1.0);
        assert_eq!(p.inactive_dim, 0.35);
        assert_eq!(p.resize_step, MAX_PANE_STEP);
    }

    #[test]
    fn blink_timeout_zero_means_forever_and_survives_sanitize() {
        // Older files without the key keep a finite default timeout.
        let c: Config = toml::from_str("[cursor]\nblink_ms=400\n").unwrap();
        assert_eq!(c.cursor.blink_timeout_ms, 10_000);
        // Zero is a valid choice (never stop), not a degenerate value.
        let c: Config = toml::from_str("[cursor]\nblink_timeout_ms=0\n").unwrap();
        assert_eq!(c.sanitized().cursor.blink_timeout_ms, 0);
    }

    #[test]
    fn tabbar_title_format_parses_and_trims() {
        let c: Config = toml::from_str("[tabbar]\ntitle_format=\"  $command [$cwd]  \"\n").unwrap();
        assert_eq!(c.tabbar.max_label_chars, 32);
        assert_eq!(c.sanitized().tabbar.title_format, "$command [$cwd]");
        // Missing key keeps the default; an empty template is a valid
        // (if degenerate) choice that falls back to `Tab N`.
        assert_eq!(Config::default().tabbar.title_format, "$command | $cwd");
        let c: Config = toml::from_str("[tabbar]\ntitle_format=\"\"\n").unwrap();
        assert_eq!(c.sanitized().tabbar.title_format, "");
        let d = Config::default();
        assert!(d.tabbar.live_title);
        assert!(d.tabbar.hover_tooltip);
        assert_eq!(d.tabbar.attention, "pulse");
        let c: Config = toml::from_str(
            "[tabbar]\nlive_title=false\nhover_tooltip=false\nattention=\" Static \"\n",
        )
        .unwrap();
        let c = c.sanitized();
        assert!(!c.tabbar.live_title);
        assert!(!c.tabbar.hover_tooltip);
        assert_eq!(c.tabbar.attention, "static");
        let c: Config = toml::from_str("[tabbar]\nattention=\"blink\"\n").unwrap();
        assert_eq!(c.sanitized().tabbar.attention, "pulse");
    }

    #[test]
    fn sanitized_repairs_degenerate() {
        let mut c = Config::default();
        c.font.size = 0.0;
        c.terminal.min_dim = 9999;
        c.terminal.max_dim = 10;
        let s = c.sanitized();
        assert_eq!(
            s.font.size, MIN_FONT_SIZE,
            "clamped into the Settings range"
        );
        assert!(s.terminal.min_dim <= s.terminal.max_dim);
    }

    #[test]
    fn corrupt_toml_fails_to_load() {
        assert!(toml::from_str::<Config>("not [valid").is_err());
        assert!(toml::from_str::<Config>("font = 42").is_err());
    }

    #[test]
    fn log_section_sanitizes_level_and_clamps_lines() {
        let c: Config = toml::from_str("[log]\nlevel=\"LOUD\"\nbuffer_lines=7\n").unwrap();
        assert_eq!(
            c.log.level, "LOUD",
            "unknown names survive parsing for repair"
        );
        assert_eq!(c.log.buffer_lines, 7);
        let s = c.sanitized();
        assert_eq!(s.log.level, "debug");
        assert_eq!(s.log.buffer_lines, MIN_LOG_BUFFER_LINES);

        // Known names are canonicalized for the picker, whatever the case.
        let c: Config = toml::from_str("[log]\nlevel=\"WARN\"\n").unwrap();
        assert_eq!(c.sanitized().log.level, "warn");

        let mut huge = Config::default();
        huge.log.buffer_lines = usize::MAX;
        assert_eq!(huge.sanitized().log.buffer_lines, MAX_LOG_BUFFER_LINES);
    }

    #[test]
    fn log_filter_string_derives_from_level_until_overridden() {
        let mut c = Config::default();
        assert_eq!(c.log.filter_string(), "cometty=debug,warn");
        c.log.level = "trace".to_string();
        assert_eq!(c.log.filter_string(), "cometty=trace,warn");
        c.log.filter = "  cometty=trace,wgpu=info  ".to_string();
        assert_eq!(c.log.filter_string(), "cometty=trace,wgpu=info");
    }

    #[test]
    fn unknown_theme_name_loads_for_panel_fallback() {
        let c: Config = toml::from_str("[theme]\nname=\"solarized\"\n").unwrap();
        assert_eq!(c.theme.name, "solarized");
        assert_eq!(c.font.size, 14.0);
    }

    #[test]
    fn links_and_clipboard_sanitize_enums() {
        let c: Config = toml::from_str(
            "[links]\nopen_modifier=\"CMD\"\nunderline=\"weird\"\ndetect_urls=false\nopen_files=false\ndetect_paths=false\nfile_opener=\"  code -g {path}:{line}:{col}  \"\n[clipboard]\nosc52=\"read-write\"\n",
        )
        .unwrap();
        assert_eq!(c.links.open_modifier, "CMD", "raw value kept for repair");
        assert_eq!(c.links.underline, "weird");
        assert!(!c.links.detect_urls);
        assert!(!c.links.open_files);
        assert!(!c.links.detect_paths);
        let s = c.sanitized();
        assert_eq!(s.links.open_modifier, "cmd");
        assert_eq!(s.links.underline, "hover", "unknown value repaired");
        assert!(!s.links.detect_urls, "boolean survives sanitize");
        assert!(!s.links.open_files, "open_files survives sanitize");
        assert!(!s.links.detect_paths, "detect_paths survives sanitize");
        assert_eq!(s.links.file_opener, "code -g {path}:{line}:{col}");
        assert_eq!(s.clipboard.osc52, "read-write");
        assert!(s.clipboard.allows_read());
        // Unknown osc52 mode falls back to write-only.
        let bad: Config = toml::from_str("[clipboard]\nosc52=\"loud\"\n").unwrap();
        assert_eq!(bad.sanitized().clipboard.osc52, "write");
        let err_mode: Config =
            toml::from_str("[terminal]\nprompt_indicators=\" ERRORS \"\n").unwrap();
        assert_eq!(err_mode.sanitized().terminal.prompt_indicators, "errors");
        let bad_mode: Config =
            toml::from_str("[terminal]\nprompt_indicators=\"rainbow\"\n").unwrap();
        assert_eq!(bad_mode.sanitized().terminal.prompt_indicators, "all");
        let off: Config = toml::from_str("[session]\nrestore=\"OFF\"\n").unwrap();
        assert!(!off.sanitized().session.restores_tabs());
        let tabs: Config = toml::from_str("[session]\nrestore=\"Tabs\"\n").unwrap();
        let tabs = tabs.sanitized().session;
        assert!(tabs.restores_tabs() && !tabs.restores_scrollback());
        let bad: Config = toml::from_str("[session]\nrestore=\"all\"\n").unwrap();
        assert_eq!(bad.sanitized().session.restore, "scrollback");
    }

    #[test]
    fn window_confirm_close_parses_sanitizes_and_roundtrips() {
        let missing: Config = toml::from_str("[window]\nwidth=900\n").unwrap();
        assert_eq!(missing.window.confirm_close, "running");
        assert_eq!(
            missing.window.confirm_close_mode(),
            ConfirmCloseMode::Running
        );

        let always: Config = toml::from_str("[window]\nconfirm_close=\" ALWAYS \"\n").unwrap();
        let always = always.sanitized();
        assert_eq!(always.window.confirm_close, "always");
        assert_eq!(always.window.confirm_close_mode(), ConfirmCloseMode::Always);

        let never: Config = toml::from_str("[window]\nconfirm_close=\"Never\"\n").unwrap();
        let never = never.sanitized();
        assert_eq!(never.window.confirm_close, "never");
        assert_eq!(never.window.confirm_close_mode(), ConfirmCloseMode::Never);

        let unknown: Config = toml::from_str("[window]\nconfirm_close=\"sometimes\"\n").unwrap();
        let unknown = unknown.sanitized();
        assert_eq!(unknown.window.confirm_close, "running");
        assert_eq!(
            unknown.window.confirm_close_mode(),
            ConfirmCloseMode::Running
        );

        let serialized = toml::to_string_pretty(&never).unwrap();
        let reloaded: Config = toml::from_str(&serialized).unwrap();
        assert_eq!(reloaded.window.confirm_close, "never");
    }

    #[test]
    fn close_exclusions_preserve_custom_and_empty_overrides() {
        let defaults: Config = toml::from_str("[window]\nwidth = 900").unwrap();
        assert_eq!(
            defaults.window.confirm_close_exclude,
            ["ssh", "mosh", "mosh-client", "et", "tmux", "screen"]
        );
        assert!(
            !defaults
                .overrides_toml()
                .unwrap()
                .contains("confirm_close_exclude")
        );

        for (array, expected) in [
            (r#"[" tmux ", "tmux", "", "SSH"]"#, &["tmux", "SSH"][..]),
            ("[]", &[][..]),
        ] {
            let config: Config =
                toml::from_str(&format!("[window]\nconfirm_close_exclude = {array}")).unwrap();
            let config = config.sanitized();
            assert_eq!(config.window.confirm_close_exclude, expected);
            let reloaded: Config = toml::from_str(&config.overrides_toml().unwrap()).unwrap();
            assert_eq!(reloaded.window.confirm_close_exclude, expected);
        }
    }

    #[test]
    fn selection_word_regex_sanitizes_and_migrates() {
        // Invalid and empty patterns repair to the default.
        let bad: Config = toml::from_str("[selection]\nword_regex=\"([a-z\"\n").unwrap();
        assert_eq!(bad.sanitized().selection.word_regex, DEFAULT_WORD_REGEX);
        let mut empty = Config::default();
        empty.selection.word_regex.clear();
        assert_eq!(empty.sanitized().selection.word_regex, DEFAULT_WORD_REGEX);
        // Custom patterns survive.
        let custom: Config = toml::from_str("[selection]\nword_regex=\"[a-z]+\"\n").unwrap();
        assert_eq!(custom.sanitized().selection.word_regex, "[a-z]+");
        // Legacy `word_extra_chars` migrates to a char class.
        let legacy: Config = toml::from_str("[selection]\nword_extra_chars=\"_-\"\n").unwrap();
        let s = legacy.sanitized();
        assert!(s.selection.word_extra_chars.is_empty());
        let re = regex::Regex::new(&s.selection.word_regex).unwrap();
        assert!(re.is_match("_"));
        assert!(re.is_match("-"));
        assert!(re.is_match("a"));
        assert!(!re.is_match(" "));
        // A set `word_regex` wins over the legacy field.
        let both: Config =
            toml::from_str("[selection]\nword_regex=\"[a-z]+\"\nword_extra_chars=\"_-\"\n")
                .unwrap();
        assert_eq!(both.sanitized().selection.word_regex, "[a-z]+");
        // The old full-file default migrates; presets and the no-op legacy
        // `_` value land on the current default or stay as chosen.
        let old: Config = toml::from_str("[selection]\nword_regex=\"[A-Za-z0-9_]+\"\n").unwrap();
        assert_eq!(old.sanitized().selection.word_regex, DEFAULT_WORD_REGEX);
        let underscore: Config =
            toml::from_str("[selection]\nword_regex=\"[A-Za-z0-9_]+\"\nword_extra_chars=\"_\"\n")
                .unwrap();
        assert_eq!(
            underscore.sanitized().selection.word_regex,
            DEFAULT_WORD_REGEX
        );
        for &(name, pattern) in WORD_REGEX_PRESETS {
            assert!(regex::Regex::new(pattern).is_ok(), "{name}");
            let mut c = Config::default();
            c.selection.word_regex = pattern.to_owned();
            assert_eq!(c.sanitized().selection.word_regex, pattern, "{name}");
        }
    }

    #[test]
    fn save_writes_only_overrides() {
        let dir =
            std::env::temp_dir().join(format!("cometty-test-overrides-{}", std::process::id()));
        let path = dir.join("config.toml");
        Config::default().save_to_path(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), "");
        assert_eq!(Config::load_from_path(&path).unwrap(), Config::default());

        let mut c = Config::default();
        c.font.size = 16.0;
        c.selection.word_regex = "[a-z]+".into();
        c.save_to_path(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let table: toml::Table = toml::from_str(&text).unwrap();
        assert_eq!(table.len(), 2, "{text}");
        assert_eq!(table["font"].as_table().unwrap().len(), 1, "{text}");
        assert_eq!(table["selection"].as_table().unwrap().len(), 1, "{text}");
        assert_eq!(Config::load_from_path(&path).unwrap(), c);

        // A legacy full file (old word default included) prunes on save.
        let mut legacy = toml::Value::try_from(Config::default()).unwrap();
        legacy["selection"]["word_regex"] = LEGACY_DEFAULT_WORD_REGEX.into();
        legacy["window"]["title"] = "mine".into();
        std::fs::write(&path, toml::to_string_pretty(&legacy).unwrap()).unwrap();
        let loaded = Config::load_from_path(&path).unwrap();
        loaded.save_to_path(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap().trim(),
            "[window]\ntitle = \"mine\""
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_roundtrips_all_sections() {
        let mut c = Config::default();
        c.theme.name = "vscode".to_string();
        c.font.size = 16.0;
        c.window.title = "test".to_string();
        c.shell.shell = "/bin/zsh".to_string();
        c.update.enabled = false;
        let dir = std::env::temp_dir().join(format!("cometty-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        c.save_to_path(&path).unwrap();
        assert!(!path.with_extension("toml.tmp").exists());
        let loaded = Config::load_from_path(&path).unwrap();
        assert_eq!(loaded.theme.name, "vscode");
        assert_eq!(loaded.font.size, 16.0);
        assert_eq!(loaded.window.title, "test");
        assert_eq!(loaded.shell.shell, "/bin/zsh");
        assert!(!loaded.update.enabled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_enabled_defaults_true_when_table_or_key_missing() {
        assert!(Config::default().update.enabled);
        let dir = std::env::temp_dir().join(format!("cometty-test-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let load = |name: &str, text: &str| {
            let path = dir.join(name);
            std::fs::write(&path, text).unwrap();
            Config::load_from_path(&path).unwrap()
        };
        // Older files predate the `[update]` table entirely.
        let no_table = load("no-table.toml", "[theme]\nname=\"vscode\"\n");
        assert!(no_table.update.enabled);
        assert_eq!(no_table.update.check_interval_hours, 1);
        assert_eq!(no_table.theme.name, "vscode");
        // An `[update]` table without `enabled` also keeps the default.
        let no_key = load("no-key.toml", "[update]\n");
        assert!(no_key.update.enabled);
        // An explicit opt-out survives load and sanitize.
        let off = load("off.toml", "[update]\nenabled=false\n");
        assert!(!off.update.enabled);
        assert_eq!(off.update.check_interval_hours, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_check_interval_keeps_valid_values_and_clamps_out_of_range_values() {
        for (hours, expected) in [(0, 1), (12, 12), (25, 24)] {
            let config: Config =
                toml::from_str(&format!("[update]\ncheck_interval_hours={hours}\n")).unwrap();
            assert_eq!(config.sanitized().update.check_interval_hours, expected);
        }
    }

    #[test]
    fn save_creates_parent_dirs() {
        let c = Config::default();
        let dir = std::env::temp_dir().join(format!(
            "cometty-test-nested-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join("a").join("b").join("config.toml");
        c.save_to_path(&path).unwrap();
        assert!(path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
