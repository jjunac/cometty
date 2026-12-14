# Configuration

cometty reads TOML from `$HOME/.config/cometty/config.toml`. Missing files or
keys use defaults. An unreadable/invalid file falls back to defaults and shows a
warning in Settings. Loaded values are repaired with the same rules the
Settings panel enforces: numbers are clamped to the panel's range (non-finite
numbers use the default), and unknown values for fixed-choice keys use the
default.

```sh
cometty --config /path/to/config.toml
cometty --theme vscode
cometty --list-themes
```

`--config` selects the file to read **and save**. `--theme` overrides the theme
for that session. Open Settings with **Cmd+,** on macOS or **Ctrl+,** elsewhere
to edit and automatically save preferences. Changes are normally live; shell,
starting directory, TERM, and default cursor shape/blinking changes affect new
tabs only. A session theme override stays active even if you save a different
preference.

External file edits are read on the next launch, not merged into an open session.
Settings edits can overwrite them. Use absolute paths for shell/cwd settings;
shell arguments support quotes and backslashes, not `$VARIABLE` or `~` expansion.

## Common settings

Only include values you want to change:

```toml
[theme]
name = "tokyo-night"

[font]
family = "monospace"
size = 14.0

[terminal]
scrollback_lines = 10000
scrollback_bytes = 134217728 # 128 MiB history budget per tab

[tabbar]
title_format = "$command | $cwd"

[links]
open_modifier = "auto"
underline = "hover"
detect_urls = true
open_files = true
detect_paths = true
file_opener = ""

[clipboard]
osc52 = "write"

[session]
restore = "scrollback"
```

## Appearance

| Section / key | Default | Meaning |
| --- | --- | --- |
| `theme.name` | `"tokyo-night"` | `tokyo-night`, `vscode`, `tomorrow-night`, `neovim`, or `iterm` |
| `theme.bold_is_bright` | `true` | Draw bold text with standard ANSI foreground colors (`0`–`7`) using their bright counterparts (`8`–`15`); backgrounds, bright/256-color, default, and truecolor are unaffected |
| `font.family` | `"monospace"` | Installed family name, or generic `monospace`, `sans`/`sans-serif`, `serif`, `cursive`, `fantasy`. Generic monospace resolves to an installed platform-appropriate family; missing glyphs/names use fallback. The Settings UI dropdown lists generic presets and shows a custom text field when another name is configured |
| `font.size` | `14.0` | Logical font size |
| `font.line_height_factor` | `1.25` | Line height relative to font size |
| `font.cell_width_factor` | `0.602` | Column width relative to font size |
| `font.underline_factor` | `0.07` | Text underline thickness relative to line height |
| `window.title` | `"cometty"` | Fallback window title when the shell supplies none |
| `window.width`, `window.height` | `800`, `600` | Initial logical window size (overridden by a restored session; editing in Settings resizes the live window) |
| `window.confirm_close` | `"running"` | Confirm before closing tabs, closing the window, or quitting: `running` (only when an active foreground process would be terminated), `always`, or `never` |
| `cursor.blink_ms` | `530` | Blink interval in milliseconds |
| `cursor.blink_timeout_ms` | `10000` | Stop blinking this long after the last keyboard, IME, or paste input; `0` blinks forever. Typing or refocusing the window restarts the blink. An unfocused window never blinks and shows a steady cursor (a hollow block for the block shape) |
| `cursor.default_shape` | `"block"` | `block`, `underline`, or `bar`; applications can change cursor style |
| `cursor.default_blinking` | `true` | Initial cursor blinking |
| `cursor.underline_factor` | `0.14` | Underline cursor thickness relative to line height |
| `cursor.bar_width_factor` | `0.3` | Bar cursor width relative to column width |

### Scrollbar and tab strip

| Section / key | Default | Meaning |
| --- | --- | --- |
| `scrollbar.track_width` | `10.0` | Track width |
| `scrollbar.min_thumb` | `20.0` | Minimum thumb height |
| `scrollbar.pad` | `2.0` | Track padding |
| `scrollbar.fade_delay_ms` | `800` | Delay before hiding at the live bottom |
| `scrollbar.fade_speed` | `5.0` | Opacity transition speed |
| `tabbar.height` | `38.0` | Strip height |
| `tabbar.min_tab_width` | `100.0` | Minimum tab width before horizontal scrolling |
| `tabbar.max_label_chars` | `32` | Label length including an ellipsis |
| `tabbar.title_format` | `"$command \| $cwd"` | Tab-label template |
| `tabbar.live_title` | `true` | A running program's own title replaces the template |
| `tabbar.attention` | `"pulse"` | Unseen-tab highlight: `pulse`, `static`, or `off` (unknown values fall back to `pulse`) |
| `tabbar.hover_tooltip` | `true` | Show a hover card with the tab's full title, running command, CPU %, and RAM usage over foreground tabs and background-popover rows |
| `tabbar.corner_radius_tab`, `tabbar.corner_radius_bar` | `8`, `10` | Tab/container corner radii |
| `tabbar.inset_x` | `38.0` | Empty chrome before the tabs (after macOS traffic lights) and after `+`, for window dragging |
| `tabbar.inset_y` | `5.0` | Vertical strip inset |
| `tabbar.close_reserve`, `tabbar.shortcut_reserve` | `20.0`, `34.0` | Space for close (plus a fixed 4-unit leading margin) and shortcut labels |
| `tabbar.gap` | `4.0` | Tab spacing |
| `tabbar.plus_diameter`, `tabbar.plus_gap` | `28.0`, `8.0` | New-tab button size and spacing |

Widths/heights/padding are logical display units. The strip remains visible on
macOS; on other platforms it hides when only one tab is open (including parked
tabs in that count). The hover `↓` button has a fixed 14-unit hit area immediately
to the right of the left-hand `×` (or in the leftmost slot for a lone foreground
tab). Its space is always reserved, so hovering never moves the title. Shortcut
hints stay on the right, omitted only when the two controls leave too little
title width for an ellipsis.

Templates support `$title` (application-supplied title), `$command` (foreground
command), `$cwd` (shell directory), and `$tab` (one-based tab number). Use
`${name}` before adjacent text and `$$` for a literal dollar sign. Unknown
variables stay literal; missing values become empty without removing separators.
If no referenced variable has a value, the label is `Tab N`.

## Terminal and shell

| Section / key | Default | Meaning |
| --- | --- | --- |
| `terminal.scrollback_lines` | `10000` | Maximum retained history rows per tab; `0` disables history |
| `terminal.scrollback_bytes` | `134217728` | History storage budget per tab, not total application RAM; `0` disables history |
| `terminal.max_cells` | `1048576` | Maximum visible cells per screen buffer; cannot exceed this hard ceiling |
| `terminal.min_dim`, `terminal.max_dim` | `1`, `1024` | Requested minimum/maximum rows or columns, also subject to total-cell limits |
| `terminal.tab_stop` | `8` | Tab-stop interval |
| `terminal.max_title_chars` | `256` | Maximum application title/cwd-label characters |
| `terminal.prompt_indicators` | `"all"` | Left-gutter `OSC 133` command exit-status bars: `"all"` (green exit `0`, red error, blue running), `"errors"` (failed commands only), or `"off"` (hide bars and remove the 6 pt left gutter) |
| `shell.shell` | `""` | Empty chooses `$SHELL` or `/bin/bash` on Unix; `$COMSPEC` or `cmd.exe` on Windows. The macOS app adds `-l` to this default; explicit values are verbatim |
| `shell.term` | `"xterm-256color"` | TERM advertised to programs |
| `shell.cwd` | `""` | Empty starts in `$HOME`, or `/` if unset |

When `shell.shell` is empty and cometty runs from its macOS app bundle, the
shell starts as a login shell (`-l`) so Finder launches read login profiles and
`path_helper` instead of launchd's minimal PATH. Set `shell.shell` explicitly
(for example `"/bin/zsh"`) to force a non-login shell.

History retains fewer rows if its storage budget is reached first. Lowering
limits can discard old output or constrain terminal dimensions. Neither history
limit controls the memory used by programs running inside the terminal.

## Input and selection

Shortcut letters are case-insensitive. `super` means Cmd on macOS and the
Super/Windows key elsewhere. The default shortcuts are listed in the
[README](../README.md#shortcuts).

| Section / key | Default | Meaning |
| --- | --- | --- |
| `input.copy_key`, `input.paste_key` | `"c"`, `"v"` | Copy/paste shortcut letters |
| `input.new_tab_key`, `input.close_tab_key`, `input.search_key` | `"t"`, `"w"`, `"f"` | New-tab/close-tab/search shortcut letters |
| `input.split_key` | `"d"` | Split shortcut letter (`Cmd+<key>` right, `Cmd+Shift+<key>` down) |
| `input.panes_super`, `input.panes_ctrl_shift` | `true`, `true` (second is `false` on macOS) | Enable the `Cmd` / `Ctrl+Shift` pane shortcuts: split, focus, resize, zoom, equalize. In a single-pane tab only the split keys are taken; the rest reach the shell (see [usage](usage.md#split-panes)) |
| `input.background_key` | `"b"` | Park/unpark and peek background tab shortcut letter |
| `input.copy_ctrl_shift`, `input.paste_ctrl_shift` | `true`, `true` | Enable Ctrl+Shift copy/paste |
| `input.copy_super`, `input.paste_super` | `true`, `true` | Enable Super copy/paste |
| `input.new_tab_ctrl`, `input.new_tab_super` | `true`, `true` | Enable Ctrl / Super new-tab shortcuts |
| `input.close_tab_ctrl_shift`, `input.close_tab_super` | `true`, `true` | Enable Ctrl+Shift / Super close-tab shortcuts |
| `input.search_ctrl` | `false` on macOS; `true` elsewhere | Enable Ctrl search shortcut; macOS preserves shell Ctrl+F by default |
| `input.search_super` | `true` | Enable Super search shortcut |
| `input.zoom_ctrl` | `false` on macOS; `true` elsewhere | Enable Ctrl font zoom (`+`/`=`/`-`/`0`, session-only); macOS preserves Ctrl for the shell |
| `input.zoom_super` | `true` | Enable Super font zoom (`+`/`=`/`-`/`0`, session-only) |
| `input.tab_switch_ctrl`, `input.tab_switch_super` | `true`, `true` | Enable Ctrl (`Ctrl+Tab`) / Super (`Super+Tab` and `Super+1–9`) tab switching |
| `input.background_super`, `input.background_ctrl_shift` | `true`, `true` | Enable Super / Ctrl+Shift park/unpark shortcuts |
| `input.peek_super_shift`, `input.peek_ctrl_shift_alt` | `true`, `false` | Enable Super+Shift / opt-in Ctrl+Shift+Alt peek-background shortcuts |
| `input.shift_page_scroll` | `true` | Enable Shift+PageUp/PageDown/Home/End history navigation |
| `input.prompt_jump_super` | `true` | Enable `Cmd+Up/Down` (macOS) / `Super+Up/Down` (Linux) `OSC 133` prompt-to-prompt jumping |
| `input.prompt_jump_ctrl_shift` | `false` on macOS; `true` elsewhere | Enable `Ctrl+Shift+Up/Down` `OSC 133` prompt-to-prompt jumping (passes through to TUIs on the alternate screen) |
| `input.lines_per_tick` | `7.0` | Mouse-wheel scroll distance |
| `input.pixel_fallback_line_height` | `20.0` | Fallback conversion for pixel-based wheel input |
| `selection.double_click_ms` | `400` | Multi-click timing window |
| `selection.word_regex` | `"[A-Za-z0-9_]+"` | Word pattern for double-click/word dragging; invalid/empty patterns use the default |

The old `selection.word_extra_chars` setting is migrated when loading old files;
use `word_regex` for new configurations.

## Links and clipboard permissions

| Section / key | Default | Meaning |
| --- | --- | --- |
| `links.open_modifier` | `"auto"` | `auto` = Cmd on macOS, Ctrl elsewhere; alternatives: `cmd`, `ctrl`, `alt`, `none` (disables activation) |
| `links.underline` | `"hover"` | `always`, `hover` (while the modifier is held), or `never` |
| `links.detect_urls` | `true` | Detect plain-text URLs (`http`, `https`, `ftp`, `mailto`, `www.`, and local `file://` when `open_files` is enabled) as well as application-provided links |
| `links.open_files` | `true` | Allow opening local `file://` hyperlinks and local paths; set `false` to refuse all local file targets and skip filesystem existence probes |
| `links.detect_paths` | `true` | Detect plain-text absolute, `~/…`, and relative local paths against the tab's working directory (only active when `open_files` is `true`) |
| `links.file_opener` | `""` | Optional command template for opening local files/directories (empty = OS default opener). Supports `{path}`, `{line}`, and `{col}` placeholders (e.g. `code -g {path}:{line}:{col}` or `zed {path}:{line}:{col}`) |
| `clipboard.osc52` | `"write"` | `off`, `write`, or `read-write` for application clipboard requests |

Web links allow `http`, `https`, `ftp`, and `mailto`. Local `file://` links
must use an empty host, `localhost`, or the local machine's hostname (remote
hosts are refused) and must exist on disk. Plain-text paths support absolute
paths, `~/…`, `./…`, `../…`, relative paths with `/` or a file extension,
quoted paths with spaces, `--flag=path`, `git diff` `a/`/`b/`
prefixes, and `:line[:col]` / `(line,col)` suffixes. Plain-text URLs and local
paths join across soft-wrapped rows and framed/alt-screen TUI panes (see
[interaction](interaction.md#hyperlinks-and-clipboard-security)).

With the OS default opener, executable files (`+x` regular files on Unix) and
dangerous bundles/installers/launchers (`.app`, `.command`, `.pkg`, `.dmg`,
`.desktop`, `.exe`, `.bat`, etc., including symlinks pointing to them) are
revealed in the file manager (`open -R` on macOS) instead of launched. With a
custom `file_opener`, bundles/installers still reveal while regular files
(including `+x` scripts) open in the configured command. `file_opener` is split
into arguments using quotes/backslashes with no shell interpolation, and
placeholders are substituted inside each argument afterwards; if `{path}` is
omitted, the resolved path is appended as the final argument. On macOS, bare
program names in `file_opener` that are not found on `PATH` also fall back
to `/opt/homebrew/bin`, `/usr/local/bin`, and `$HOME/.local/bin`.

**Clipboard reads are a privacy risk:** `read-write` allows a terminal program
(including a remote program) to request your clipboard contents. `write` allows
programs to set it but not read it. OSC 52 transfers are limited to 1 MiB of text;
normal copy/paste is separate. An input-full/oversized-paste notice means that
input was not sent; wait for the program to read and retry with a smaller paste.

## Split panes

| Section / key | Default | Meaning |
| --- | --- | --- |
| `panes.divider_width` | `1.0` | Divider thickness in logical points, `0`–`8`; `0` makes panes touch |
| `panes.inactive_dim` | `0.35` | How far unfocused panes fade toward the background, `0.0`–`0.8` (applies to truecolor text too) |
| `panes.focus_border` | `true` | Outline the focused pane (and the zoomed pane) |
| `panes.resize_step` | `2` | Cells moved per keyboard resize step, `1`–`64` |
| `panes.inherit_cwd` | `true` | A new split starts in the focused pane's working directory instead of `shell.cwd` |

Invalid values are clamped when the file loads. Divider width changes resize
panes immediately; the rest repaint.

## Session restore

| Section / key | Default | Meaning |
| --- | --- | --- |
| `session.restore` | `"scrollback"` | `scrollback` reopens the tabs with their history and screen contents; `tabs` reopens the tabs, their working directories, the active tab, and the window size/position without contents; `off` forgets the session at quit |

The session is saved when you quit (Cmd+Q, or closing the window) with tabs open.
Closing every tab, so the window closes by itself, starts fresh next time. Shells
start fresh in their saved directories: running programs and fullscreen state are
not restored, and directories that no longer exist fall back to `shell.cwd`.
With `scrollback`, each tab's history and primary screen (never a fullscreen
program's screen) are replayed above a bold accent-colored `Session restored: <date>` block that
names the setting to change. Contents are captured only at quit, so a crash
restores tabs without them. While one cometty instance is running, other
instances start fresh and do not change its saved session. The snapshot lives in
`${XDG_STATE_HOME:-$HOME/.local/state}/cometty/session.toml`, and scrollback
dumps in the owner-only `scrollback/` directory next to it; dumps are deleted
once no snapshot references them. Split tabs save their layout, the focused and
zoomed pane, and one working directory and scrollback dump per pane (format
version 2; version 1 files still load as single-pane tabs, but older builds do
not read version 2).

## Logs

| Section / key | Default | Meaning |
| --- | --- | --- |
| `log.level` | `"debug"` | cometty recording level: `off`, `error`, `warn`, `info`, `debug`, `trace` |
| `log.filter` | `""` | Optional RUST_LOG-style recording directives overriding `level` |
| `log.buffer_lines` | `1000` | Retained log entries, clamped to 100–100,000; large messages may reduce the retained count |

The default records cometty debug messages and dependency warnings. To add
graphics diagnostics, for example:

```toml
[log]
filter = "cometty=debug,wgpu=debug,warn"
```

The Logs window's level/text filters only change what is displayed. Recording
continues while it is closed; its contents are in-memory, not a persistent log
file. Invalid recording filters keep the previous valid filter and show an error.
stderr logging independently follows `RUST_LOG` (default `error`). To disable
**all** recording, use `filter = "off"` and launch with `RUST_LOG=off`.

OSC clipboard contents are redacted, but other logs can include titles, paths,
and URL previews. Review copied logs before sharing them.

## Updates

| Section / key | Default | Meaning |
| --- | --- | --- |
| `update.enabled` | `true` | Check GitHub for a new release 5 s after launch and then daily. From `Cometty.app`, a verified update is also downloaded in the background and installed only after you choose **Restart to update**; other launches only announce new releases |

A file without an `[update]` table or `enabled` key keeps the default. Settings →
**Updates** → **Check for updates automatically** toggles it and saves the
change automatically.

Turning it off stops automatic network requests: it clears the check schedule,
cancels a running check or download, and hides the notice. You can still run a
one-off check on demand with **Settings → Updates → Check for updates** without
re-enabling automatic checks. Turning it off does not stop an install already
running after **Restart to update**, or launch housekeeping, which cleans the
staging directory without network access. Turning it back on checks about one
second later. See the [User Guide](usage.md#automatic-updates) for user-facing
behavior or [updates](update.md) for the technical architecture and trust model.
