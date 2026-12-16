# Themes, Fonts & Appearance

Every visual setting in Cometty—from the color theme and font metrics to cursor blinking, split-pane dimming, and tab-bar geometry—can be adjusted live in **Settings** (`Cmd+,` on macOS / `Ctrl+,` on Linux) or configured in `~/.config/cometty/config.toml`.

While Settings is open, clicking the terminal behind it won't select terminal text, open a link, or send a mouse click to a running app.

## Built-in color themes

Cometty ships with five curated dark color themes:

| Theme name | Description |
| --- | --- |
| `tokyo-night` *(default)* | Deep indigo background with vibrant Tokyo Night accents |
| `vscode` | Classic VS Code Dark+ terminal palette |
| `tomorrow-night` | Balanced, low-contrast Tomorrow Night colors |
| `neovim` | Modern Neovim default dark palette |
| `iterm` | Classic iTerm2 dark palette |

### Switching themes

- **In-app Settings:** Open **Settings → Theme → Color theme** (`Cmd+,` / `Ctrl+,`). The change applies immediately across all open tabs and panes and saves automatically.
- **macOS menu bar:** Choose **View → Theme** to switch themes with one click.
- **Config file:** Set `[theme] name = "tokyo-night"` in `~/.config/cometty/config.toml`.
- **Session-only CLI override:** Launch with `cometty --theme vscode` (or list available names with `cometty --list-themes`). A CLI override applies for that session without overwriting your saved preference.

### Bold ANSI color brightening

By default (`[theme] bold_is_bright = true`), bold text styled with standard ANSI foreground colors (`0`–`7`) renders using their bright counterparts (`8`–`15`). Background colors, 256-color indexed entries, default foreground, and 24-bit truecolor text are unaffected. Set `bold_is_bright = false` if you want bold text to change font weight only.

## Fonts & temporary zoom

```toml
[font]
family = "monospace"
size = 14.0
line_height_factor = 1.25
cell_width_factor = 0.602
underline_factor = 0.07
```

- **Font family:** `[font] family` accepts any installed font family name on your system (such as `"JetBrains Mono"`, `"SF Mono"`, or `"Fira Code"`), or a generic family (`"monospace"`, `"sans"`, `"serif"`, `"cursive"`, `"fantasy"`). Missing glyphs automatically fall back to system fonts covering emoji, CJK, and symbols.
  - *Note:* In the Settings UI (`Cmd+,`), the **Family** dropdown lists generic presets and reveals a custom text field whenever a named font family is set in `config.toml`.
- **Font size & cell metrics:** Adjust `size` (`6.0`–`72.0` pt), `line_height_factor` (`0.5`–`3.0`), and advanced `cell_width_factor` / `underline_factor` live in Settings.
- **Temporary session zoom:** Quickly zoom the terminal font in or out for the current session without modifying your saved `config.toml`:
  - **Zoom in:** `Cmd++` / `Cmd+=` (macOS) or `Ctrl++` / `Ctrl+=` (Linux)
  - **Zoom out:** `Cmd+-` (macOS) or `Ctrl+-` (Linux)
  - **Reset to saved size:** `Cmd+0` (macOS) or `Ctrl+0` (Linux)
  - Editing `[font] size` in Settings clears any temporary zoom offset.

## Cursor shapes & blinking

```toml
[cursor]
default_shape = "block"      # "block", "underline", or "bar"
default_blinking = true
blink_ms = 530
blink_timeout_ms = 10000
underline_factor = 0.14
bar_width_factor = 0.3
```

- **Cursor shape:** Choose `"block"`, `"underline"`, or `"bar"` for new tabs. Running applications (like `vim` or `nvim`) can still dynamically switch cursor styles via `DECSCUSR` escape sequences.
- **Energy-friendly blink timeout:** To avoid unnecessary background wakeups and GPU frames while idle, the cursor blinks only while the window is focused and automatically pauses blinking **10 seconds** after your last keyboard, IME, or paste input (`[cursor] blink_timeout_ms = 10000`). Typing or re-focusing the window immediately restarts the blink. Set `blink_timeout_ms = 0` if you prefer the cursor to blink continuously whenever the window is focused.
- **Unfocused window indicator:** When the Cometty window loses focus, the cursor stops blinking and a `"block"` cursor draws as a hollow outline.

## Split-pane, tab bar & scrollbar appearance

- **Split panes (`[panes]`):** Customize the divider thickness (`divider_width`, `0.0`–`8.0` pt; `0` makes panes touch), how far unfocused panes dim toward the background (`inactive_dim`, `0.0`–`0.8`, default `0.35`), and whether the focused pane draws an accent outline (`focus_border = true`).
- **Tab bar (`[tabbar]`):** Customize strip height (`height`), minimum tab width before horizontal scrolling (`min_tab_width`), maximum label characters (`max_label_chars`), corner radii (`corner_radius_tab`, `corner_radius_bar`), and horizontal drag insets (`inset_x`).
- **Scrollbar (`[scrollbar]`):** Customize track width (`track_width`), minimum thumb height (`min_thumb`), padding (`pad`), and how quickly the scrollbar fades out when resting at the live bottom (`fade_delay_ms`, `fade_speed`).
