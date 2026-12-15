# Tabs, Background Tabs & Split Panes

Cometty is designed around fast multi-session workflows: smart tabs that tell you what is running and when a job needs you, background (parked) tabs for long-lived processes, and split panes for side-by-side work.

## Smart tabs

### Tab titles and custom templates

By default, each tab displays your foreground command and current working directory:

```text
$command | $cwd
```

When a running program sets its own terminal title via `OSC 0`/`1`/`2` (such as `opencode`, `nvim`, or `ssh`), that live title replaces the template while the program runs and returns to `$command | $cwd` once you are back at the shell prompt.

You can customize the template in **Settings → Tab bar → Title format** (`[tabbar] title_format`) using:

- `$command` — active foreground process name
- `$cwd` — working directory (`~`-shortened)
- `$title` — application-supplied `OSC 0`/`1`/`2` title
- `$tab` — one-based tab number
- `${name}` — variable before adjacent text (use `$$` for a literal `$`)

If you prefer always using your template even when a program sets a title, set `[tabbar] live_title = false`.

### Hover tooltips with live CPU & RAM

Hover any tab in the tab bar—or any parked tab row inside the background-tab popover—to open a Chrome-style tooltip card showing:

- The tab's full untruncated title
- The running foreground command line
- Live process-tree **CPU %** and **RAM** usage across the shell and its child processes

You can toggle this card in **Settings → Tab bar → Show tab hover tooltip** (`[tabbar] hover_tooltip = true`).

### Tab actions, reordering, and context menu

- **Switch, open, close:** Click a tab to focus it, click **+** (`Cmd+T` on macOS / `Ctrl+T` on Linux) to open a new tab, or click **×** (`Cmd+W` / `Ctrl+Shift+W`) to close it.
- **Jump by number or cycle:** Use `Cmd+1–9` (`Super+1–9` on Linux) to jump directly to a tab, or `Ctrl+Tab` / `Ctrl+Shift+Tab` to cycle forward and backward.
- **Drag to reorder:** Drag any tab left or right along the strip. Hold near either edge of a crowded strip to auto-scroll. Release to drop, or press **Esc** (or release outside the strip) to cancel. Your tab order is preserved across session restores.
- **Move the window (macOS):** Drag the empty space before the first tab (after the macOS traffic lights) or to the right of the **+** button to move the window.
- **Right-click context menu:** Right-click any tab for quick actions:
  - **Duplicate Tab** — opens a new tab immediately beside it in the same working directory
  - **Split Right** / **Split Down** — splits that tab's focused pane without even switching away from your current tab
  - **Send to Background** — parks the tab into the background tray
  - **Move Left** / **Move Right** — reorders the tab by one slot
  - **Copy Path** — copies the tab's current working directory path to the clipboard
  - **Close Tab**, **Close Other Tabs**, **Close Tabs to the Right** — bulk closes apply only to foreground tabs and leave parked background tabs untouched

> On macOS, the tab strip is always visible because it integrates the window titlebar and traffic lights. On Linux, the tab strip hides automatically when only one tab is open (counting parked tabs).

## Program status badges & attention glow

### Program status badges (`OSC 7501`)

Programs that report session state via `OSC 7501` (such as `opencode`) display compact status counts right inside the tab pill for sessions that are:

- **Waiting on you** (blocked on user input or confirmation)
- **Working** (actively running)
- **Failed** (exited or stopped with an error)
- **Finished** (completed while the tab was unseen; clears as soon as you view the tab)
- **Idle**

In a tab with split panes, the tab badge aggregates program status counts across all panes in that tab.

### Unseen-tab attention glow

A tab you are not currently viewing (either an inactive tab, or the active tab while the Cometty window is unfocused) glows whenever:

- A program rings the terminal bell (`BEL` / `0x07`)
- A program sends a notification
- A tracked job finishes or starts waiting on you

Viewing the tab immediately clears its attention state. You can configure the highlight in **Settings → Tab bar → Attention** (`[tabbar] attention`):

- `"pulse"` *(default)* — plays a short pulse animation and settles into a steady glow
- `"static"` — shows a steady glow without pulsing
- `"off"` — disables the attention glow

## Background (parked) tabs

Parked tabs let you keep long-running dev servers, log tails, Docker stacks, or file watchers alive without taking up horizontal space in your main tab strip.

1. **Park a tab:** Hover a tab and click **↓** (to the right of `×`), press `Cmd+B` (macOS) / `Ctrl+Shift+B` (Linux) on the active tab, or right-click a tab and choose **Send to Background**. The tab moves into a compact tray badge next to **+** showing the number of parked tabs.
2. **Activity dot:** A colored indicator dot on the tray badge shows when a background tab has a running job and changes color when a background command finishes.
3. **Peek & manage:** Press `Cmd+Shift+B` (macOS) / `Super+Shift+B` (Linux; or opt-in `Ctrl+Shift+Alt+B`) to peek at the most recently parked tab, or click the tray badge to open the parked-tabs popover:
   - **Click a row** to preview that parked tab in place without unparking it or altering your foreground tab strip.
   - **Click `↑`** (or press `Cmd+B` / `Ctrl+Shift+B` while peeking) to restore the tab back to the foreground tab strip.
   - **Click `×`** to close the parked tab (respecting close confirmation if a job is running).
   - **Click any foreground tab** to exit the preview; the previewed tab remains safely parked.
4. **Parking the last visible tab:** If you park the only visible foreground tab, Cometty automatically opens a fresh shell in the same working directory so the window always has an active foreground tab.

Parked tabs and their scrollback are saved and restored with your session.

## Split panes

Any tab can be subdivided into up to **16 panes**, arranged in an arbitrary horizontal and vertical split tree. Every pane runs its own independent shell, scrollback history, selection, and find bar.

| Action | macOS | Linux |
| --- | --- | --- |
| Split right | `Cmd+D` | `Ctrl+Shift+D` |
| Split down | `Cmd+Shift+D` | `Ctrl+Shift+Alt+D` |
| Focus pane (Left / Right / Up / Down) | `Cmd+Alt+Arrows` | `Alt+Shift+Arrows` |
| Resize pane divider | `Cmd+Ctrl+Arrows` | `Ctrl+Alt+Shift+Arrows` |
| Zoom / unzoom focused pane | `Cmd+Shift+Enter` | `Ctrl+Shift+Enter` |
| Equalize pane sizes | `Cmd+Shift+E` | `Ctrl+Shift+E` |
| Close focused pane (or tab if last) | `Cmd+W` | `Ctrl+Shift+W` |

### Working with panes

- **Inheriting working directory:** By default (`[panes] inherit_cwd = true`), splitting a pane starts the new shell in the focused pane's current working directory.
- **Focus & dimming:** Click any pane or use the focus shortcuts to switch between panes. The focused pane is outlined in the theme's accent color (`[panes] focus_border = true`) while unfocused panes fade toward the background (`[panes] inactive_dim = 0.35`).
- **Scrolling without changing focus:** Scrolling the mouse wheel or trackpad scrolls whichever pane is under the pointer without moving keyboard focus away from your active pane. Clicking a pane focuses it first.
- **Resizing & equalizing:** Drag any divider with the mouse, or use the keyboard resize shortcuts to move the nearest divider by `[panes] resize_step` cells (default `2`). Use **Equalize Panes** (`Cmd+Shift+E` / `Ctrl+Shift+E`) to redistribute space evenly. Panes never shrink below 1×1 cells.
- **Zooming a pane:** Press `Cmd+Shift+Enter` (`Ctrl+Shift+Enter` on Linux) to temporarily expand the focused pane to fill the entire tab behind a **Zoomed** indicator badge while other panes keep running in the background. Press the shortcut again, split, or move focus to another pane to restore the split layout.
- **Per-pane attention:** If an unfocused pane inside your visible tab rings the bell or finishes a tracked job, that pane is outlined in yellow until you focus it.
- **Closing panes:** When a pane's shell exits—or you press `Cmd+W` / `Ctrl+Shift+W`—only that pane closes and its neighbors expand to fill the space. Closing the last pane in a tab closes the tab.
