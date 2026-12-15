# Keyboard & Mouse Shortcuts

Cometty uses `Cmd` (`Super`) as the primary application modifier on macOS so standard `Ctrl` keys (such as `Ctrl+C`, `Ctrl+W`, `Ctrl+F`, `Ctrl+R`) stay completely free for your shell, readline, and TUI apps. On Linux, both `Super` and standard terminal `Ctrl`/`Ctrl+Shift` shortcuts work out of the box.

## Tabs & background tabs

| Action | macOS | Linux |
| --- | --- | --- |
| New tab | `Cmd+T` | `Ctrl+T` or `Super+T` |
| Close focused pane, then tab | `Cmd+W` | `Ctrl+Shift+W` or `Super+W` |
| Close window | `Cmd+Shift+W` | — |
| Next tab | `Ctrl+Tab` or `Cmd+Tab` *(in-app)* | `Ctrl+Tab` or `Super+Tab` |
| Previous tab | `Ctrl+Shift+Tab` | `Ctrl+Shift+Tab` or `Super+Shift+Tab` |
| Jump to tab 1–9 | `Cmd+1` … `Cmd+9` | `Super+1` … `Super+9` |
| Park / unpark background tab | `Cmd+B` | `Ctrl+Shift+B` or `Super+B` |
| Peek most recent background tab | `Cmd+Shift+B` | `Super+Shift+B` (or opt-in `Ctrl+Shift+Alt+B`) |

## Split panes

| Action | macOS | Linux |
| --- | --- | --- |
| Split pane right | `Cmd+D` | `Ctrl+Shift+D` or `Super+D` |
| Split pane down | `Cmd+Shift+D` | `Ctrl+Shift+Alt+D` or `Super+Shift+D` |
| Focus pane (Left / Right / Up / Down) | `Cmd+Alt+Arrows` | `Alt+Shift+Arrows` or `Super+Alt+Arrows` |
| Resize pane divider | `Cmd+Ctrl+Arrows` | `Ctrl+Alt+Shift+Arrows` or `Super+Ctrl+Arrows` |
| Zoom / unzoom focused pane | `Cmd+Shift+Enter` | `Ctrl+Shift+Enter` or `Super+Shift+Enter` |
| Equalize pane sizes | `Cmd+Shift+E` | `Ctrl+Shift+E` or `Super+Shift+E` |

*(In a single-pane tab, only the split shortcuts are intercepted; focus, resize, zoom, and equalize keys pass straight through to the shell.)*

## Clipboard, selection & shell integration (`OSC 133`)

| Action | macOS | Linux |
| --- | --- | --- |
| Copy selection | `Cmd+C` or `Ctrl+Shift+C` | `Ctrl+Shift+C` or `Super+C` |
| Paste clipboard | `Cmd+V` or `Ctrl+Shift+V` | `Ctrl+Shift+V` or `Super+V` |
| Select all (buffer or alt screen) | `Cmd+A` | `Super+A` |
| Select command output (`OSC 133`) | `Cmd+Shift+A` | `Super+Shift+A` |
| Copy command output (`OSC 133`) | `Cmd+Shift+C` | `Super+Shift+C` |
| Previous prompt (`OSC 133`) | `Cmd+Up` | `Super+Up` or `Ctrl+Shift+Up` |
| Next prompt (`OSC 133`) | `Cmd+Down` | `Super+Down` or `Ctrl+Shift+Down` |

## Search, scrollback & appearance

| Action | macOS | Linux |
| --- | --- | --- |
| Open / focus search bar | `Cmd+F` | `Ctrl+F` or `Super+F` |
| Find next match | `Enter`, `F3`, or `Cmd+G` | `Enter`, `F3`, or `Super+G` |
| Find previous match | `Shift+Enter`, `Shift+F3`, or `Cmd+Shift+G` | `Shift+Enter`, `Shift+F3`, or `Super+Shift+G` |
| Close search bar | `Esc` | `Esc` |
| Page up / down in scrollback | `Shift+PageUp` / `Shift+PageDown` | `Shift+PageUp` / `Shift+PageDown` |
| Jump to top / live bottom | `Shift+Home` / `Shift+End` | `Shift+Home` / `Shift+End` |
| Clear scrollback history | `Cmd+K` | `Super+K` |
| Zoom font in (session-only) | `Cmd++` / `Cmd+=` | `Ctrl++` / `Ctrl+=` or `Super++` |
| Zoom font out (session-only) | `Cmd+-` | `Ctrl+-` or `Super+-` |
| Reset font zoom | `Cmd+0` | `Ctrl+0` or `Super+0` |
| Open Settings | `Cmd+,` | `Ctrl+,` |
| Open Logs viewer | `Cmd+Shift+L` | `Ctrl+Shift+L` |

## Mouse gestures & modifiers

- **Click & drag:** Select text by character.
- **Double-click (+ drag):** Select by word (using `[selection] word_regex`).
- **Triple-click (+ drag):** Select by whole line.
- **Quadruple-click** *(or click a left-gutter `OSC 133` exit bar)*: Select a single command's output.
- **`Cmd+Click` (macOS) / `Ctrl+Click` (Linux):** Open the hovered URL, `file://` link, or local file path (configurable via `[links] open_modifier`).
- **`Shift` + mouse click/drag/wheel:** Force local text selection or local history scrolling when a TUI app (`vim`, `tmux`, `htop`) is capturing mouse reporting.
- **Wheel over unfocused split pane:** Scrolls the pane under the cursor without changing keyboard focus.
- **Drag tab / right-click tab:** Reorder tabs along the tab bar, or open the tab context menu.
- **Drag empty tab-bar chrome (macOS):** Drag the empty region before the first tab or after `+` to move the window.

## Customizing shortcuts

You can customize shortcut letters (`copy_key`, `paste_key`, `new_tab_key`, `close_tab_key`, `search_key`, `background_key`, `split_key`) and individually enable or disable `Cmd/Super` vs `Ctrl`/`Ctrl+Shift` bindings in **Settings → Input** (`Cmd+,` / `Ctrl+,`) or under `[input]` in `config.toml`. See [Configuration Reference → Input and selection](configuration.md#input-and-selection) for all keys.

## macOS native menu bar

On macOS, Cometty provides a full native menu bar whose accelerators update live when you change your `[input]` settings:

- **Cometty:** About Cometty, Check for Updates…, Settings… (`Cmd+,`), Services, Hide, Quit (`Cmd+Q`)
- **Shell:** New Tab, Duplicate Tab, Split Pane Right / Down, Zoom Pane, Equalize Panes, Send Tab to Background / Return to Tab Bar, Peek Background Tab, Close Pane/Tab, Close Other Tabs, Close Tabs to the Right, Close Window (`Cmd+Shift+W`)
- **Edit:** Cut, Copy, Paste, Select All, Select Command Output, Copy Command Output, Copy Path, Find submenu (Find…, Find Next, Find Previous), Clear Scrollback
- **View:** Theme quick-switcher submenu, Zoom In / Zoom Out / Actual Size, Previous Prompt / Next Prompt, Scroll to Top / Scroll to Bottom, Enter Full Screen
- **Window:** Minimize, Zoom, Select Next/Previous Tab, Move Tab Left/Right, Tab 1–9 jumpers, Bring All to Front
- **Help:** macOS Help search, Logs… (`Cmd+Shift+L`), What's New…, User Guide, Releases, Report an Issue…
