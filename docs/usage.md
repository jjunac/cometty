# User Guide

This guide covers everyday workflows, installation options, automatic updates,
privacy defaults, and known limitations in Cometty. For every config key and
default value, see the [Configuration Reference](configuration.md).

## Installing and launching

### macOS installer options

The [README](../README.md#install) shows the default one-line install for macOS
13 or later (universal binary for Apple Silicon and Intel). You can pass options
to `install.sh` via `sh -s --`:

```sh
curl -fsSL https://raw.githubusercontent.com/jjunac/cometty/main/install.sh | sh -s -- --version 0.3.0 --dir ~/Applications
```

Available flags:

- `--version X.Y.Z` (or `COMETTY_VERSION`) — install a specific release instead
  of the latest published release.
- `--dir PATH` (or `COMETTY_INSTALL_DIR`) — install directory (defaults to
  `/Applications`, falling back to `~/Applications` if not writable).
- `--force` — install even if Cometty is currently running from the destination.
- `-h` / `--help` — show installer help.

### Manual macOS installation

Download `Cometty-<version>-macos-universal.zip` from the
[releases page](https://github.com/jjunac/cometty/releases/latest), unzip it,
and move `Cometty.app` to `/Applications`.

Because release builds are ad-hoc signed and not notarized yet, macOS blocks a
browser-downloaded copy on first launch. Either clear its quarantine flag:

```sh
xattr -dr com.apple.quarantine /Applications/Cometty.app
```

or try opening Cometty once, then open **System Settings → Privacy & Security**
and click **Open Anyway** next to Cometty.

### Login shell and command-line flags

- When launched from `Cometty.app`, Cometty starts your default shell as a
  **login shell** (`-l`), so Finder launches inherit your normal login `PATH` and
  shell profiles. Set `[shell] shell` explicitly in `config.toml` if you prefer
  a non-login shell.
- When launched from a terminal or built from source (see
  [CONTRIBUTING.md](../CONTRIBUTING.md#building-from-source)), Cometty starts
  `$SHELL` in your home directory (falling back to `/bin/bash`), and requires a
  graphical desktop and working graphics adapter.
- Command-line flags:

```sh
cometty --theme tokyo-night
cometty --list-themes
cometty --config ~/.config/cometty/config.toml
cometty --help
```

`--theme` overrides your saved theme for the current session only; `--config`
selects the file to read and save.

## Tabs, status badges, and background tabs

### Tab titles and reordering

- Tabs show your foreground command and working directory by default
  (`$command | $cwd`). When a running program sets its own title (for example
  `opencode`), that live title replaces the template while it runs.
- Hover a tab in the tab bar—or a parked tab row inside the background-tab
  popover—to see a Chrome-style tooltip with its full untruncated title,
  running command line, and live process-tree CPU and RAM usage (toggle in
  **Settings → Tab bar → Show tab hover tooltip** or `[tabbar] hover_tooltip`).
- Click a tab to switch to it, its **×** (or `Cmd+W` on macOS / `Ctrl+Shift+W`
  on Linux) to close it, or **+** (or `Cmd+T` / `Ctrl+T`) to open a new tab.
- Right-click any tab in the tab bar for tab actions: **Duplicate Tab** (opens a
  new tab beside it in the same directory), **Split Right** / **Split Down**
  (split that tab's focused pane without switching to it), **Send to
  Background**, **Move Left** / **Move Right**, **Copy Path**, **Close Tab**, **Close Other Tabs**,
  and **Close Tabs to the Right** (bulk closes affect foreground tabs only and
  leave parked background tabs untouched).
- Drag a tab left or right to reorder it; hold near either edge of a crowded tab
  strip to scroll. Release to drop, or press **Esc** to cancel. Dropping outside
  the strip cancels rather than opening a new window. Tab order is saved with
  your session.
- On macOS, drag the empty space around the tabs (not the tabs or their buttons)
  to move the window.

### Program status badges and attention glow

- Programs that report their state (such as `opencode`) show per-tab counts next
  to the tab title for sessions **waiting on you**, **working**, **failed**,
  **finished**, or **idle**. A session counts as finished until you view its tab
  (closing a busy session counts too).
- A tab you aren't currently viewing (an inactive tab, or the active tab while
  the window is unfocused) glows when its program needs your attention, rings
  the bell, or sends a notification. Configure the style with
  `[tabbar] attention` (`"pulse"`, `"static"`, or `"off"`).

### Background (parked) tabs

Use parked tabs for long-running processes like dev servers or file watchers
that you want to keep alive without taking up a slot in the tab strip:

- **Park:** Hover a tab and click **↓**, or press `Cmd+B` (macOS) /
  `Ctrl+Shift+B` (Linux) to park the active tab. It moves behind a compact count
  badge next to **+**.
- **Peek & manage:** Press `Cmd+Shift+B` (macOS) / `Super+Shift+B` (Linux; opt-in
  `Ctrl+Shift+Alt+B` via `[input] peek_ctrl_shift_alt`) to peek at the most
  recent parked tab, or click the tray badge to list all parked tabs:
  - Click a row to preview it in place (the tab strip stays unchanged).
  - Click **↑** (or press `Cmd+B` / `Ctrl+Shift+B` while peeking) to move it
    back to the tab strip.
  - Click **×** to close it.
  - Click any foreground tab to leave the preview; the previewed tab stays
    parked.
- **Activity indicator:** A dot on the tray badge marks a running job and
  changes color when a background task finishes.
- **Last visible tab:** Parking the only visible foreground tab opens a fresh
  shell prompt in the same working directory so the window always keeps one
  foreground tab. Parked tabs are saved with your session.

### Split panes

Split the focused pane with `Cmd+D` (right) or `Cmd+Shift+D` (down); off macOS
use `Ctrl+Shift+D` and `Ctrl+Shift+Alt+D`. Each pane has its own shell,
scrollback, selection, and find bar, and a new pane starts in the focused
pane's working directory (`[panes] inherit_cwd`).

- **Focus:** click a pane, or `Cmd+Alt+Arrow` (`Alt+Shift+Arrow`). The focused
  pane is outlined and the others are dimmed (`[panes] inactive_dim`, `0.35` by
  default).
- **Resize:** drag a divider, or move the nearest divider with `Cmd+Ctrl+Arrow`
  (`Ctrl+Alt+Shift+Arrow`) by `[panes] resize_step` cells. **Equalize Panes**
  (`Cmd+Shift+E`) gives panes equal space. Panes never shrink below one cell.
- **Zoom:** `Cmd+Shift+Enter` (`Ctrl+Shift+Enter`) makes the focused pane fill
  the tab behind a "Zoomed" badge; the other panes keep running. Press it again,
  split, or move focus to another pane to restore the layout.
- **Close:** `Cmd+W` closes the focused pane, and closes the tab when it is the
  last one. A pane whose shell exits closes by itself. Closing a pane or tab
  with a running program in any pane asks first, per `[window] confirm_close`.
- **Attention:** a bell or program result in a pane you are not typing in
  outlines it in yellow until you focus it; the tab glows if it is not on screen.
  A tab's badge counts program status across all its panes.
- **Wheel and clicks:** the wheel scrolls the pane under the pointer without
  moving focus; a click focuses the pane first, then acts there.

A tab holds at most 16 panes. Splitting needs room for two panes of at least
one cell each.

## Search, selection, and clickable links

### Search

- Press `Cmd+F` (macOS) or `Ctrl+F` (Linux) to open or re-focus the search bar.
- Queries are **smart-case**: all-lowercase queries ignore case, while including
  any uppercase character makes the search case-sensitive.
- Press **Enter** / **Shift+Enter** (or **F3** / **Shift+F3**, or **Cmd+G** /
  **Cmd+Shift+G** on macOS / **Super+G** / **Super+Shift+G** on Linux) to step
  forward and backward through matches with wrap-around; press **Esc** to close.

### Selection, scrollback, and mouse input

- Drag to select text, double-click to select a word, triple-click to select
  a full line, quadruple-click (with `OSC 133` shell integration) to select a
  command's output, or press `Cmd+A` (macOS, or **Edit → Select All**) /
  `Super+A` (Linux) to select the whole buffer (or the visible screen while a
  fullscreen TUI is active).
- Press `Cmd+K` (macOS, or **Edit → Clear Scrollback**) / `Super+K` (Linux) to
  clear scrollback history and return to the live bottom (no-op while a
  fullscreen TUI owns the alternate screen).
- Scroll through history with the mouse wheel, trackpad, scrollbar, **View →
  Scroll to Top / Bottom**, or `Shift+PageUp` / `Shift+PageDown` / `Shift+Home`
  / `Shift+End`.
- Hold **Shift** to select or scroll locally when a terminal application (such
  as `vim` or `tmux`) is capturing mouse input.

### Shell integration (`OSC 133`)

When your shell emits standard FinalTerm / `OSC 133` semantic prompt marks
(`A` prompt start, `B` command input start, `C` command executed, `D;code`
command finished), Cometty enables:

- **Prompt-to-prompt jumping:** Press `Cmd+Up` / `Cmd+Down` on macOS
  (`Super+Up` / `Super+Down` or `Ctrl+Shift+Up` / `Ctrl+Shift+Down` on Linux,
  or **View → Previous Prompt / Next Prompt**) to jump cleanly between prompts
  in scrollback.
- **Single-command output selection and copy:**
  - Press `Cmd+Shift+A` (`Super+Shift+A` on Linux, or **Edit → Select Command
    Output**) to select the output of the latest command (or the command at the
    top of the viewport when scrolled up).
  - Press `Cmd+Shift+C` (`Super+Shift+C` on Linux, or **Edit → Copy Command
    Output**) to copy that output directly to your clipboard.
  - Click a command's left-gutter indicator bar, or quadruple-click anywhere
    inside a command or its output, to select that command's output.
- **Exit-status indicators:** Marked prompt rows display a slim colored bar in
  the left margin—green for exit `0`, red for non-zero exits, and blue while a
  command is running. Hover a bar to inspect the exact exit code (for example
  `Exit 127 · Click to select output`). Configure with
  `[terminal] prompt_indicators` (`"all"`, `"errors"`, or `"off"`).
- **Cleaner prompt-vs-job tracking:** Shell builtins, functions, async prompt
  helpers, and integrated remote `ssh` shells track running vs. at-prompt state
  accurately, expiring stale `OSC 7501` working/blocked records and updating
  background-tab completion indicators when commands finish.

**Shell setup:** Fish 3.4+ and prompt frameworks such as Starship emit
`OSC 133` out of the box. For stock **zsh**, add to `~/.zshrc`:

```zsh
_cometty_precmd() {
  local rc=$?
  if (( _cometty_cmd_ran )); then
    printf '\e]133;D;%d\a' "$rc"
    _cometty_cmd_ran=0
  fi
  printf '\e]133;A\a'
}
_cometty_preexec() {
  _cometty_cmd_ran=1
  printf '\e]133;C\a'
}
autoload -Uz add-zsh-hook
add-zsh-hook precmd _cometty_precmd
add-zsh-hook preexec _cometty_preexec
PS1="${PS1}%{\e]133;B\a%}"
```

For **bash** (4.4+ with `PS0`), add to `~/.bashrc`:

```bash
_cometty_prompt_cmd() {
  local rc=$?
  if [[ -n "$_cometty_cmd_ran" ]]; then
    printf '\e]133;D;%d\a' "$rc"
    _cometty_cmd_ran=
  fi
  printf '\e]133;A\a'
}
PS0='\[\e]133;C\a\]'
PROMPT_COMMAND="_cometty_prompt_cmd${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
PS1="${PS1}\[\e]133;B\a\]"
```

*(In bash, set `_cometty_cmd_ran=1` via a `DEBUG` trap if you want `D;code`
emitted only after executed commands rather than empty Enters; Cometty ignores
`133;D` without a preceding `133;C` either way.)*

### Clickable URLs and local paths

Hold **Cmd** (macOS) or **Ctrl** (Linux) and click to open:

- Web links (`http`, `https`, `ftp`, `mailto`, and `www.`).
- Local `file://` URLs (remote hosts are refused).
- Existing local file or directory paths—absolute, `~/…`, or relative to the
  tab's working directory—including `:line:col` and `(line,col)` compiler
  locations.

To open clicked files directly in your editor at the clicked line, set
`[links] file_opener` in `config.toml` (for example
`code -g {path}:{line}:{col}` or `zed {path}:{line}:{col}`). To disable local
file opening completely, set `[links] open_files = false`.

## Cursor, settings, logs, and session restore

### Live settings, Logs viewer, and macOS menu bar

- Open **Settings** with `Cmd+,` (macOS, or **Cometty → Settings…**) or `Ctrl+,`
  (Linux). Changes apply live and save automatically; modified rows show a reset
  button on hover, and each section (or the whole dialog) can be reset to
  defaults.
- Direct edits to `~/.config/cometty/config.toml` take effect on the next
  launch. Shell, TERM, starting-directory, and default cursor shape/blinking
  edits apply to newly opened tabs.
- Open the built-in **Logs** viewer with `Cmd+Shift+L` (macOS, or **Help →
  Logs…**) or `Ctrl+Shift+L` (Linux) for troubleshooting. Display filters in the
  Logs window are independent of what is recorded; see
  [Configuration → Logs](configuration.md#logs).
- On macOS, the menu bar exposes **Cometty** (About, Check for Updates…,
  Settings…, Services, Hide, Quit), **Shell** (New/Duplicate/Close Tab,
  Split Pane Right/Down, Zoom Pane and Equalize Panes (with small layout icons),
  Background/Peek tab actions, bulk foreground closes, Close Window `Cmd+Shift+W`),
  **Edit** (Cut/Copy/Paste/Select All, Select/Copy Command Output, Copy Path,
  Find submenu, Clear Scrollback), **View** (Theme quick-switcher, Zoom
  In/Out/Actual Size, Previous/Next Prompt, Scroll to Top/Bottom, Full Screen), **Window** (Minimize, Zoom, tab switching and
  reordering, macOS window management), and **Help** (Help search, Logs…, What's New…,
  User Guide, Releases, Report an Issue…). Menu shortcuts follow your `[input]`
  settings live.
- Zoom the terminal font temporarily for the current session with `Cmd++` /
  `Cmd+=`, `Cmd+-`, and `Cmd+0` on macOS (`Ctrl++` / `Ctrl+=`, `Ctrl+-`, and
  `Ctrl+0` on Linux, plus numpad `+`/`-`/`0`), without changing your saved
  `[font] size` in `config.toml`. Editing `[font] size` in Settings clears the
  temporary zoom.

### Cursor blinking

The cursor blinks only while the window is focused, and stops blinking 10
seconds after your last input; typing or returning to the window restarts it.
Set `[cursor] blink_timeout_ms = 0` to keep blinking as long as the window has
focus. When the window loses focus, a block cursor is drawn as an outline.

### Session restore

Quitting with tabs open (`Cmd+Q` or closing the window) saves your window size
and position, tab order (including parked tabs), each tab's working directory,
and its scrollback so they reopen on the next launch.

- Split tabs restore their layout (split directions, sizes, which pane was
  focused or zoomed) with each pane's working directory and scrollback.
- Each restored tab shows its previous contents above a highlighted
  `Session restored: <date>` block.
- Closing every tab yourself ends the session so the next launch starts fresh
  with a single tab.
- Running programs are not restarted, and a fullscreen application (`vim`,
  `less`) left open at quit comes back as the underlying shell screen.
- Set `[session] restore = "tabs"` to reopen tabs without scrollback contents,
  or `"off"` to always start fresh.

## Automatic updates

Cometty checks for new releases about 5 seconds after launch and then every 24
hours. Only published releases on the
[releases page](https://github.com/jjunac/cometty/releases) are offered.

To turn automatic checks off, clear **Settings → Updates → Check for updates
automatically** (enabled by default), or set `[update] enabled = false` in
`config.toml`. You can also click **Settings → Updates → Check for updates** at
any time to check immediately, even when automatic checks are off. Each check
fetches the static `latest.json` release manifest from GitHub Releases and sends
only a `User-Agent` header containing your Cometty version and an `Accept`
header.

### In-place updates (`Cometty.app` on macOS)

When running from a writable Applications folder (such as `/Applications`),
Cometty downloads and verifies updates in the background and shows a small
notice in the bottom-right corner. It reads **Cometty X is available.
Downloading…** (then **Verifying…**) while the update is prepared, and
**Cometty X is ready.** once it can be installed.

- **Restart to update** quits Cometty (saving your session like a normal quit),
  swaps the app bundle in place, and relaunches it.
- **Later** dismisses the notice until the next launch (or until you click
  **Check for updates** for an available, un-staged release).
- If other Cometty windows from the same app bundle are running, the notice asks
  you to quit them first before restarting.
- If installation fails (for example, macOS denies modifying apps), the notice
  explains why and keeps **Restart to update** available so you can retry.
- Because release builds are ad-hoc signed, macOS may ask again for privacy
  permissions you granted Cometty (such as Full Disk Access) after an update.

### Notify-only installs

Some installs cannot update in place:

- The app runs from a read-only location.
- macOS runs it from a temporary App Translocation path because it was opened
  directly from Downloads without moving it first.
- You launched Cometty via `cargo install`, `cargo run`, or on Linux.

In these cases (and whenever an automatic download fails), the notice displays
**Cometty X is available.** with a **View release** button—and suggests moving
the app to a writable Applications folder when that would enable in-place
updates.

### What is verified

Cometty downloads updates over HTTPS from GitHub and verifies the archive
against the SHA-256 checksum published with the release. That catches corrupted
or truncated downloads, but not a compromised release account. Builds are not
notarized, and macOS Gatekeeper does not re-check updates downloaded by Cometty
itself. If you want stronger manual control, turn off automatic checks and
update from the releases page.

### What's new

The first time you start a newer version than the last one you ran, Cometty
opens a **What's new in Cometty X** window listing the changes. It works the
same however you upgraded: an in-app update, `install.sh`, or replacing the app
yourself.

- If you skipped versions, it lists each one since the last you ran, newest
  first, up to 10, with a **Full changelog on GitHub** button for the rest.
- The window is a movable, resizable overlay. **Close** (or its title-bar `x`)
  marks the version as seen, so quitting without closing it shows it again next
  launch. **View on GitHub** opens that release's page.
- Maintenance entries (`chore`, `ci`, `docs`, …) are collapsed; click the
  **Maintenance** line to expand it.
- Choose **Help → What's New…** (macOS) to reopen the current version's notes at
  any time. That does not change what counts as seen.
- A first-ever launch, or a launch after a downgrade, shows nothing. Cometty
  keeps the last-seen version in `~/.local/state/cometty/last-version` (under
  `$XDG_STATE_HOME` when set). Delete that file to see it again.

The text is the project's [`CHANGELOG.md`](../CHANGELOG.md), compiled into the
app, so it needs no network access.

## Safety and privacy

- **Clipboard (`OSC 52`):** Applications can write to your clipboard by default,
  but cannot read it. Set `[clipboard] osc52 = "off"` to block all application
  clipboard access. Only enable `"read-write"` if you trust every application
  you run—including remote SSH sessions—to read your clipboard.
- **Local file opening:** App bundles, installers, and launchers (`.app`,
  `.command`, `.pkg`, `.dmg`, `.desktop`, `.exe`, etc.) are always revealed in
  Finder / your file manager rather than launched. Executable regular files
  (`+x` binaries/scripts) are also revealed under the OS default opener (while
  opening in your editor when a custom `[links] file_opener` is configured).
- **Restored scrollback on disk:** At quit, each tab's history—which may contain
  secrets printed to your terminal—is written to
  `${XDG_STATE_HOME:-$HOME/.local/state}/cometty/scrollback/` with owner-only
  permissions. It is deleted shortly after the next launch, when you close every
  tab, or when `[session] restore` is `"tabs"` or `"off"`. Use `"tabs"` or
  `"off"` if terminal history should never be written to disk.
- **Oversized paste / full input notices:** An input-full or oversized-paste
  notice means the input was **not sent**. Wait for the running program to drain
  input, then retry with a smaller paste.
- **Closing tabs and quitting:** By default (`[window] confirm_close = "running"`),
  closing a tab (`Cmd+W` / `Ctrl+Shift+W`, tab `×`, or bulk tab closes), closing
  the window (`Cmd+Shift+W` or the window close button), or quitting (`Cmd+Q` /
  Dock Quit) asks for confirmation whenever an active foreground process (such
  as `ssh`, `nvim`, a build, or an agent—including jobs running in parked
  background tabs on window close or quit) would be terminated. Idle shell
  prompts close immediately. Press **Enter** to confirm or **Esc** to cancel,
  and change the behavior in **Settings → Window → Confirm close** (`"running"`,
  `"always"`, or `"never"`). Closing the last shell closes the window and starts
  fresh on the next launch.

## Known limitations

- **Bell:** The bell makes no sound and does not flash the screen; it only makes
  an unseen tab glow.
- **Program status & notifications:** Status messages are not displayed (only
  per-tab counts). Desktop notifications and terminal progress bars (`OSC 9;4`)
  are not supported yet.
- **Wrapped rows:** Search does not span displayed row boundaries (plain-text
  URLs and local paths do join across soft-wrapped rows and framed/alt-screen
  TUI panes).
- **Font picker in Settings:** Named installed fonts work via `[font] family` in
  `config.toml`, while the Settings UI dropdown currently lists only generic
  presets (showing a text field once a custom family is set).
- **Session restore edge cases:** Scrollback is captured only on a normal quit
  (after a crash, tabs restore without their previous contents). Restoring into
  a narrower window re-wraps long lines.
- **Split panes:** Link underlines, the prompt-gutter tooltip, and the find bar
  act on the focused pane; hovering another pane does not show them. Pane
  shortcuts have no native menu accelerator for focus and resize (they work from
  the keyboard). A saved layout from this version is not read by older builds.
- **Memory caps:** Large scrollbacks, many open tabs, and dense searches can use
  significant memory; scrollback limits apply per tab, not as an application-wide
  RAM ceiling.
- **Platforms:** Prebuilt releases currently cover macOS 13+ only (ad-hoc
  signed, not notarized).
