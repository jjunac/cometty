# Configuration Reference

Cometty reads its configuration from `$HOME/.config/cometty/config.toml`. Missing files or keys automatically use built-in defaults.

## How configuration works

- **Live in-app Settings (`Cmd+,` / `Ctrl+,`):** Open Settings at any time to edit preferences with sliders, dropdowns, toggles, and validation hints. Changes apply immediately and save automatically to `config.toml`. Modified rows reveal a reset button on hover, and you can reset an individual section or the entire configuration to defaults.
- **Live vs. new-tab settings:** Most settings (theme, font size, scrollback limits, pane dimming, shortcuts, link rules, log filters) apply live to all existing tabs. `[shell]` settings (`shell`, `term`, `cwd`) and initial cursor defaults (`default_shape`, `default_blinking`) apply to newly opened tabs and panes.
- **Load-time repair & validation:** If `config.toml` contains out-of-range numbers, they are clamped to the Settings panel's accepted range (non-finite values use the default); unknown values for fixed-choice keys fall back to the default. If the TOML file is unreadable or syntactically invalid, Cometty falls back to defaults and displays a warning banner in Settings.
- **Precedence (`defaults < config.toml < CLI flags`):**
  ```sh
  cometty --config /path/to/config.toml
  cometty --theme vscode
  cometty --list-themes
  ```
  `--config` selects the file to both read **and save**. `--theme` overrides the theme for that session only without overwriting your saved preference.
- **External edits:** Direct edits to `config.toml` on disk are read on the next launch (saving in the in-app Settings dialog overwrites the file with the running state). Saved files contain only the values that differ from the defaults, so keys you never changed follow future default improvements; a value set back to its default is removed from the file. Use absolute paths for `[shell] shell` and `[shell] cwd`; shell arguments support quotes and backslashes, not `$VARIABLE` or `~` expansion.

## Starter `config.toml` example

Only include the keys you want to change from their defaults:

```toml
[theme]
name = "tokyo-night"

[font]
family = "monospace"
size = 14.0

[terminal]
scrollback_lines = 10000
scrollback_bytes = 134217728 # 128 MiB history budget per pane
prompt_indicators = "all"

[tabbar]
title_format = "$command | $cwd"

[panes]
inactive_dim = 0.35

[links]
open_modifier = "auto"
underline = "hover"
detect_urls = true
open_files = true
detect_paths = true
file_opener = ""             # e.g. "code -g {path}:{line}:{col}"

[clipboard]
osc52 = "write"

[session]
restore = "scrollback"
```

---

## Appearance (`[theme]`, `[font]`, `[window]`, `[cursor]`)

| Section / key | Default | Meaning |
| --- | --- | --- |
| `theme.name` | `"tokyo-night"` | Built-in color theme: `tokyo-night`, `vscode`, `tomorrow-night`, `neovim`, or `iterm` |
| `theme.bold_is_bright` | `true` | Draw bold text with standard ANSI foreground colors (`0`–`7`) using their bright counterparts (`8`–`15`); backgrounds, bright/256-color, default, and truecolor are unaffected |
| `font.family` | `"monospace"` | Installed font family name, or generic `monospace`, `sans`/`sans-serif`, `serif`, `cursive`, `fantasy`. Generic monospace resolves to a platform-appropriate family; missing glyphs use system fallback. The Settings UI dropdown lists generic presets and reveals a text field when a custom family name is configured |
| `font.size` | `14.0` | Logical font size in points (`6.0`–`72.0`) |
| `font.line_height_factor` | `1.25` | Line height relative to font size (`0.5`–`3.0`) |
| `font.cell_width_factor` | `0.602` | Column width relative to font size (`0.3`–`1.5`) |
| `font.underline_factor` | `0.07` | Text underline thickness relative to line height (`0.0`–`0.5`) |
| `window.title` | `"cometty"` | Fallback window title when the shell supplies none |
| `window.width`, `window.height` | `800`, `600` | Initial logical window size (`100`–`10000`; overridden by a restored session; editing in Settings resizes the live window) |
| `window.confirm_close` | `"running"` | Confirm before closing panes/tabs, closing the window, or quitting: `running` (only when an active foreground process not on the exclusion list would be terminated), `always`, or `never` |
| `window.confirm_close_exclude` | `["ssh", "mosh", "mosh-client", "et", "tmux", "screen"]` | Exact, case-sensitive foreground executable names that don't trigger confirmation in `running` mode. Set to `[]` to exclude nothing. `always` ignores this list |
| `cursor.blink_ms` | `530` | Blink interval in milliseconds (`1`–`10000`) |
| `cursor.blink_timeout_ms` | `10000` | Stop blinking this long after the last keyboard, IME, or paste input (`0`–`600000`; `0` blinks forever). Typing or refocusing restarts blinking. Unfocused windows never blink and show a steady cursor (hollow outline for `block`) |
| `cursor.default_shape` | `"block"` | Initial cursor shape for new panes: `block`, `underline`, or `bar` (applications can change it via `DECSCUSR`) |
| `cursor.default_blinking` | `true` | Initial cursor blinking for new panes |
| `cursor.underline_factor` | `0.14` | Underline cursor thickness relative to line height (`0.0`–`1.0`) |
| `cursor.bar_width_factor` | `0.3` | Bar cursor width relative to column width (`0.05`–`1.0`) |

## Scrollbar and tab strip (`[scrollbar]`, `[tabbar]`)

| Section / key | Default | Meaning |
| --- | --- | --- |
| `scrollbar.track_width` | `10.0` | Track width in logical points (`2.0`–`64.0`) |
| `scrollbar.min_thumb` | `20.0` | Minimum thumb height (`4.0`–`200.0`) |
| `scrollbar.pad` | `2.0` | Track padding (`0.0`–`32.0`) |
| `scrollbar.fade_delay_ms` | `800` | Delay before hiding at the live bottom (`0`–`10000` ms) |
| `scrollbar.fade_speed` | `5.0` | Opacity transition speed (`0.1`–`50.0`) |
| `tabbar.height` | `38.0` | Tab strip height (`0.0`–`200.0`) |
| `tabbar.min_tab_width` | `100.0` | Minimum tab width before horizontal scrolling (`10.0`–`1000.0`) |
| `tabbar.max_label_chars` | `32` | Maximum label length including ellipsis (`1`–`256`) |
| `tabbar.title_format` | `"$command \| $cwd"` | Tab-label template (`$title`, `$command`, `$cwd`, `$tab`) |
| `tabbar.live_title` | `true` | Show a running program's own `OSC 0`/`1`/`2` title instead of `title_format` while a job runs |
| `tabbar.attention` | `"pulse"` | Unseen-tab highlight: `pulse`, `static`, or `off` |
| `tabbar.hover_tooltip` | `true` | Show a hover card with the tab's full title, running command, CPU %, and RAM usage over foreground tabs and background-popover rows |
| `tabbar.corner_radius_tab`, `tabbar.corner_radius_bar` | `8`, `10` | Tab and container corner radii (`0`–`24`) |
| `tabbar.inset_x` | `38.0` | Empty chrome before tabs (after macOS traffic lights) and after `+`, used for window dragging (`0.0`–`200.0`) |
| `tabbar.inset_y` | `5.0` | Vertical strip inset (`0.0`–`200.0`) |
| `tabbar.close_reserve`, `tabbar.shortcut_reserve` | `20.0`, `34.0` | Reserved space for close button and shortcut hints (`0.0`–`200.0`) |
| `tabbar.gap` | `4.0` | Spacing between tabs (`0.0`–`200.0`) |
| `tabbar.plus_diameter`, `tabbar.plus_gap` | `28.0`, `8.0` | New-tab `+` button diameter (`8.0`–`200.0`) and spacing (`0.0`–`200.0`) |

Tab templates support `$title` (application-supplied title), `$command` (foreground command), `$cwd` (`~`-shortened directory), and `$tab` (1-based tab number). Use `${name}` before adjacent text and `$$` for a literal dollar sign. If every referenced variable is empty, the label falls back to `Tab N`.

## Terminal and shell (`[terminal]`, `[shell]`)

| Section / key | Default | Meaning |
| --- | --- | --- |
| `terminal.scrollback_lines` | `10000` | Maximum retained logical history lines per pane (`0`–`1000000`); `0` disables history |
| `terminal.scrollback_bytes` | `134217728` | Retained history storage budget per pane in bytes (`0`–`1 GiB`, default `128 MiB`); `0` disables history |
| `terminal.max_cells` | `1048576` | Maximum visible cells per live screen buffer (`1`–`1048576`) |
| `terminal.min_dim`, `terminal.max_dim` | `1`, `1024` | Minimum and maximum rows or columns, also bounded by `max_cells` |
| `terminal.tab_stop` | `8` | Horizontal tab-stop interval (`1`–`64`) |
| `terminal.max_title_chars` | `256` | Maximum application title / working-directory label length (`1`–`4096`) |
| `terminal.prompt_indicators` | `"all"` | Left-gutter `OSC 133` command exit-status bars: `"all"` (green exit `0`, red error, blue running), `"errors"` (failed commands only), or `"off"` (hide bars and remove the 6 pt left gutter) |
| `shell.shell` | `""` | Command to launch. Empty chooses `$SHELL` or `/bin/bash` on Unix (`$COMSPEC` or `cmd.exe` on Windows). When empty and launched from `Cometty.app` on macOS, starts as a login shell (`-l`); explicit values run verbatim |
| `shell.term` | `"xterm-256color"` | `TERM` environment variable advertised to child processes |
| `shell.cwd` | `""` | Starting directory for new tabs. Empty starts in `$HOME` (or `/` if unset) |

## Split panes (`[panes]`)

| Section / key | Default | Meaning |
| --- | --- | --- |
| `panes.divider_width` | `1.0` | Divider thickness in logical points (`0.0`–`8.0`; `0` makes panes touch) |
| `panes.inactive_dim` | `0.35` | How far unfocused panes fade toward the background (`0.0`–`0.8`; applies to truecolor text too) |
| `panes.focus_border` | `true` | Outline the focused pane (and zoomed pane) with the theme's accent color |
| `panes.resize_step` | `2` | Cells moved per keyboard resize step (`1`–`64`) |
| `panes.inherit_cwd` | `true` | Start new splits in the focused pane's working directory instead of `shell.cwd` |

## Input and selection (`[input]`, `[selection]`)

Shortcut letters are single case-insensitive ASCII letters/digits. `super` refers to `Cmd` on macOS and the `Super`/`Windows` key on Linux.

| Section / key | Default | Meaning |
| --- | --- | --- |
| `input.copy_key`, `input.paste_key` | `"c"`, `"v"` | Copy and paste shortcut letters |
| `input.new_tab_key`, `input.close_tab_key`, `input.search_key` | `"t"`, `"w"`, `"f"` | New-tab, close-pane/tab, and search shortcut letters |
| `input.background_key` | `"b"` | Park/unpark and peek background tab shortcut letter |
| `input.split_key` | `"d"` | Split pane shortcut letter (`Cmd+<key>` right, `Cmd+Shift+<key>` down) |
| `input.copy_ctrl_shift`, `input.paste_ctrl_shift` | `true`, `true` | Enable `Ctrl+Shift` copy and paste |
| `input.copy_super`, `input.paste_super` | `true`, `true` | Enable `Cmd`/`Super` copy and paste |
| `input.new_tab_ctrl`, `input.new_tab_super` | `true`, `true` | Enable `Ctrl` and `Cmd`/`Super` new-tab shortcuts |
| `input.close_tab_ctrl_shift`, `input.close_tab_super` | `true`, `true` | Enable `Ctrl+Shift` and `Cmd`/`Super` close-pane/tab shortcuts |
| `input.search_ctrl` | `false` on macOS; `true` elsewhere | Enable `Ctrl` search shortcut (off on macOS so `Ctrl+F` stays free for readline forward-char) |
| `input.search_super` | `true` | Enable `Cmd`/`Super` search shortcut |
| `input.zoom_ctrl` | `false` on macOS; `true` elsewhere | Enable `Ctrl` font zoom (`+`/`=`/`-`/`0`, session-only) |
| `input.zoom_super` | `true` | Enable `Cmd`/`Super` font zoom (`+`/`=`/`-`/`0`, session-only) |
| `input.tab_switch_ctrl`, `input.tab_switch_super` | `true`, `true` | Enable `Ctrl` (`Ctrl+Tab`) and `Cmd`/`Super` (`Super+Tab`, `Super+1–9`) tab switching |
| `input.background_super`, `input.background_ctrl_shift` | `true`, `true` | Enable `Cmd`/`Super` and `Ctrl+Shift` park/unpark shortcuts |
| `input.peek_super_shift`, `input.peek_ctrl_shift_alt` | `true`, `false` | Enable `Cmd`/`Super+Shift` and opt-in `Ctrl+Shift+Alt` peek-background shortcuts |
| `input.panes_super`, `input.panes_ctrl_shift` | `true`, `false` on macOS (`true` elsewhere) | Enable `Cmd`/`Super` and `Ctrl+Shift` pane shortcuts (split, focus, resize, zoom, equalize) |
| `input.shift_page_scroll` | `true` | Enable `Shift+PageUp/PageDown/Home/End` scrollback navigation |
| `input.prompt_jump_super` | `true` | Enable `Cmd+Up/Down` (macOS) / `Super+Up/Down` (Linux) `OSC 133` prompt jumping |
| `input.prompt_jump_ctrl_shift` | `false` on macOS; `true` elsewhere | Enable `Ctrl+Shift+Up/Down` `OSC 133` prompt jumping |
| `input.lines_per_tick` | `7.0` | Mouse-wheel scroll distance in lines (`0.1`–`100.0`) |
| `input.pixel_fallback_line_height` | `20.0` | Fallback line height for pixel-based wheel events (`1.0`–`200.0`) |
| `selection.double_click_ms` | `400` | Multi-click timing window in milliseconds (`0`–`5000`) |
| `selection.word_regex` | `"[\w\-./~:@+%#=?&]*[\w\-/~@+%#=&]"` | Regular expression for double-click word selection. The default selects shell tokens whole (Unicode words, paths with `:line:col`, URLs, emails, `--flag=value`, versions, `host:port`) and drops a trailing `.`, `:` or `?`. Settings offers presets (Shell token, Path, Unicode word, ASCII word, Non-blank). Invalid or empty patterns fall back to the default; the previous default `"[A-Za-z0-9_]+"` is migrated to the new one on load (use `"[[:alnum:]_]+"` to keep that behavior); legacy `word_extra_chars` is migrated automatically |

## Links and clipboard permissions (`[links]`, `[clipboard]`)

| Section / key | Default | Meaning |
| --- | --- | --- |
| `links.open_modifier` | `"auto"` | Modifier required to underline and click links: `auto` (`Cmd` on macOS, `Ctrl` elsewhere), `cmd`, `ctrl`, `alt`, or `none` (disables click-to-open) |
| `links.underline` | `"hover"` | When link underlines appear: `always`, `hover` (while `open_modifier` is held), or `never` |
| `links.detect_urls` | `true` | Detect plain-text URLs (`http`, `https`, `ftp`, `mailto`, `www.`, and local `file://` when `open_files` is enabled) in addition to `OSC 8` links |
| `links.open_files` | `true` | Allow opening local `file://` links and detected local paths; `false` refuses all local file targets and skips filesystem existence probes |
| `links.detect_paths` | `true` | Detect plain-text absolute, `~/…`, and relative local paths against the pane's working directory (active only when `open_files = true`) |
| `links.file_opener` | `""` | Optional command template for opening local files/directories (empty = OS default opener). Supports `{path}`, `{line}`, and `{col}` placeholders (e.g. `code -g {path}:{line}:{col}` or `zed {path}:{line}:{col}`) |
| `clipboard.osc52` | `"write"` | `OSC 52` application clipboard access: `off`, `write` (apps may copy to clipboard), or `read-write` (apps may also read clipboard contents) |

## Session restore (`[session]`)

| Section / key | Default | Meaning |
| --- | --- | --- |
| `session.restore` | `"scrollback"` | What quitting with open tabs remembers for the next launch: `scrollback` (tabs, split layouts, working directories, window geometry, and scrollback contents), `tabs` (everything except scrollback contents), or `off` (forget session on quit) |

Session snapshots are stored in `${XDG_STATE_HOME:-$HOME/.local/state}/cometty/session.toml` with owner-only scrollback dumps in `scrollback/` beside it. See [Sessions, Updates & What's New](sessions-and-updates.md#automatic-session-restore) for full details.

## Logs (`[log]`)

| Section / key | Default | Meaning |
| --- | --- | --- |
| `log.level` | `"debug"` | Recording level for Cometty's own logs in the in-app buffer: `off`, `error`, `warn`, `info`, `debug`, `trace` |
| `log.filter` | `""` | Optional `RUST_LOG`-style recording directives overriding `level` (empty = `cometty=<level>,warn`) |
| `log.buffer_lines` | `1000` | Maximum retained log entries in memory (`100`–`100000`) |

See [Logs, Safety & Troubleshooting](troubleshooting.md#built-in-logs-viewer) for filtering tips.

## Updates (`[update]`)

| Section / key | Default | Meaning |
| --- | --- | --- |
| `update.enabled` | `true` | Check GitHub Releases for a new version 5 s after launch and then at the configured interval; when running from a writable `Cometty.app` on macOS, also download and stage verified updates in the background for a confirmed **Restart to update** |
| `update.check_interval_hours` | `1` | Whole hours to wait after a check finishes before the next automatic check (`1`–`24`). Editing this setting leaves an already scheduled check unchanged. |

See [Sessions, Updates & What's New](sessions-and-updates.md#automatic-updates-macos) for user-facing update behavior or [Developer Docs → Updates](../dev/update.md) for the technical architecture and trust model.
