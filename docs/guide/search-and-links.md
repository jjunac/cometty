# Scrollback, Search & Clickable Links

Cometty keeps a compact, reflowable scrollback history for every pane, pairs it with smart-case search, and turns URLs and local file paths into one-click links.

You can use the tab bar while viewing older output; there's no need to scroll back to the live prompt first.

## Scrollback history & reflow

- **Scrolling:** Use the mouse wheel, trackpad, draggable scrollbar thumb, **View → Scroll to Top / Bottom** (macOS), or keyboard shortcuts:
  - `Shift+PageUp` / `Shift+PageDown` — page up or down through history
  - `Shift+Home` / `Shift+End` — jump to the top of history or back to the live bottom
- **Non-destructive resize reflow:** Resizing the window, splitting a pane, or zooming the font dynamically re-wraps primary-screen lines and scrollback history to fit the new width without clipping or losing text. Fullscreen TUI apps on the alternate screen (`vim`, `htop`, `less`) manage their own layout via `SIGWINCH`.
- **Clearing scrollback:** Press `Cmd+K` (macOS, or **Edit → Clear Scrollback**) or `Super+K` (Linux) to wipe scrollback history and snap back to the live prompt. (While a fullscreen TUI owns the alternate screen, `Cmd+K` is ignored so it doesn't disrupt the app.)
- **History budget:** Each pane retains up to `10,000` logical lines (`[terminal] scrollback_lines`) or `128 MiB` of storage (`[terminal] scrollback_bytes`), whichever limit is reached first. Setting either to `0` disables scrollback history.

## Selecting and copying text

| Gesture / Shortcut | Selection |
| --- | --- |
| Click and drag | Character-by-character selection |
| Double-click (or double-click and drag) | Word selection (matched by `[selection] word_regex`) |
| Triple-click (or triple-click and drag) | Full line selection |
| Quadruple-click, or click a left-gutter exit bar | Single command's output (requires [`OSC 133` shell integration](shell-integration.md)) |
| `Cmd+Shift+A` (macOS) / `Super+Shift+A` (Linux) | Select latest command's output (or top visible command when scrolled up) |
| `Cmd+Shift+C` (macOS) / `Super+Shift+C` (Linux) | Copy latest command's output directly to clipboard |
| `Cmd+A` (macOS) / `Super+A` (Linux) | Select the entire scrollback + screen buffer (or visible screen in a fullscreen TUI) |

- **Copy & paste:** Use `Cmd+C` / `Cmd+V` on macOS or `Ctrl+Shift+C` / `Ctrl+Shift+V` on Linux (both modifier sets are enabled by default and configurable under `[input]`).
- **Bypassing TUI mouse capture (`Shift`):** When a terminal application like `vim`, `nvim`, `tmux`, or `htop` enables mouse reporting, normal clicks and wheel scrolls are sent to the program. Hold **Shift** while clicking, dragging, or scrolling to force local text selection or local history scrolling.
- **Custom word pattern:** Double-click word boundaries follow `[selection] word_regex`. The default selects shell tokens whole—paths like `~/src/main.rs:42:7`, URLs, `user@host`, `--flag=value`, `v1.2.3`, `127.0.0.1:8080`, and non-ASCII words—while stopping at spaces, quotes, brackets, `,;|` and dropping a trailing `.`, `:` or `?`. Pick a preset (Shell token, Path, Unicode word, ASCII word, Non-blank) or edit the regex live in **Settings → Selection → Word regex** with instant validation.

## Searching scrollback

1. **Open search:** Press `Cmd+F` (macOS) or `Ctrl+F` (Linux) to open the find bar in the focused pane (or re-focus the search input if it is already open).
2. **Smart-case matching:** Queries are case-insensitive when typed in all lowercase, and automatically switch to case-sensitive matching as soon as your query contains any uppercase letter.
3. **Navigate matches:**
   - **Next match:** `Enter`, `F3`, or `Cmd+G` (macOS) / `Super+G` (Linux)
   - **Previous match:** `Shift+Enter`, `Shift+F3`, or `Cmd+Shift+G` (macOS) / `Super+Shift+G` (Linux)
   - Navigation wraps around between the first and last match and scrolls the viewport to keep the active match visible while new output arrives.
4. **Close search:** Press `Esc` or click the find bar's close button to dismiss search and return keyboard focus to the terminal.

## Clickable URLs & local file paths

Hold **Cmd** (macOS) or **Ctrl** (Linux) and hover over any link to underline it, then click while holding the modifier to open it:

- **Explicit hyperlinks (`OSC 8`):** Links emitted directly by CLI tools and modern test runners.
- **Plain-text web URLs:** `http://`, `https://`, `ftp://`, `mailto:`, and `www.` links (`[links] detect_urls = true`).
- **Local `file://` URLs:** Allowed when pointing to the local machine (empty host, `localhost`, or the local hostname); remote `file://` hosts are refused.
- **Plain-text local file & directory paths:** Resolved against the pane's current working directory (`[links] detect_paths = true`) and checked for existence on disk. Supported forms include:
  - Absolute paths (`/Users/…`, `/etc/…`), home-relative paths (`~/…`), and explicit relative paths (`./…`, `../…`)
  - Relative paths containing `/` or a recognized file extension (`src/main.rs`, `docs/guide/index.md`)
  - Quoted paths containing spaces, `--flag=path/to/file` arguments, and `git diff` `a/…` or `b/…` prefixes
  - Compiler and grep location suffixes: `path/to/file.rs:42:10` or `path/to/file.rs(42,10)`

> **Wrapped lines & TUI panes:** Cometty automatically joins plain-text URLs and local paths across soft-wrapped terminal rows as well as inside framed or alternate-screen TUI panes (such as `tmux` splits or box-drawn panels).

### Opening clicked files in your editor (`file_opener`)

By default, clicking a local file opens it with your operating system's default application. To jump straight to the clicked line and column in your code editor, set `[links] file_opener` in **Settings → Links → File opener** or `~/.config/cometty/config.toml`:

| Editor | `file_opener` setting |
| --- | --- |
| **VS Code** | `code -g {path}:{line}:{col}` |
| **Zed** | `zed {path}:{line}:{col}` |
| **Cursor** | `cursor -g {path}:{line}:{col}` |
| **Sublime Text** | `subl {path}:{line}:{col}` |

- Placeholders `{path}`, `{line}`, and `{col}` are substituted safely per argument without shell interpolation (defaulting `{line}` and `{col}` to `1` when the clicked path has no line/column suffix).
- If `{path}` is omitted from the template, the resolved file path is appended as the final argument.
- On macOS, if a bare command like `code` or `zed` is not on the GUI launch `PATH`, Cometty also checks `/opt/homebrew/bin`, `/usr/local/bin`, and `~/.local/bin`.
- For safety, app bundles and installers (`.app`, `.pkg`, `.dmg`, `.command`, `.desktop`, `.exe`) are always revealed in Finder / your file manager rather than executed. To disable local file opening and filesystem probes entirely, set `[links] open_files = false`.
