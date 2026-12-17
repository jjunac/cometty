# Sessions, Updates & What's New

Cometty preserves your workspace across restarts, guards running processes against accidental tab or window closes, and keeps macOS installs up to date with background release checks and an in-app changelog.

## Automatic session restore

When you quit Cometty with tabs open (`Cmd+Q` on macOS or closing the window), Cometty saves a snapshot of your workspace so you can pick up right where you left off on the next launch:

- **Window size and position**
- **Foreground and parked background tabs** in their exact order
- **Split-pane layouts** (split directions, divider ratios, which pane was focused, and whether a pane was zoomed)
- **Each pane's working directory** (queried directly from the OS kernel; if a directory no longer exists on launch, it falls back to `[shell] cwd`)
- **Each pane's scrollback history and primary screen** (when `[session] restore = "scrollback"`)

### What happens on restore

- Each restored pane replays its saved history and primary screen above a highlighted **`Session restored: <date>`** banner.
- A fresh shell starts in each pane's saved working directory. Running programs are not restarted, and if a fullscreen TUI app (`vim`, `less`, `htop`) was open when you quit, Cometty restores the underlying primary shell screen rather than the alternate TUI buffer.
- **Closing every tab yourself** (so the window closes when the last shell exits) clears the saved session so your next launch starts fresh with a single tab.
- **Crash recovery & multiple instances:** Tab and pane layouts are saved when tabs change, while scrollback dumps are captured at quit; after an unexpected crash, your tabs and split layouts still restore in their saved directories (without scrollback contents). If a second Cometty instance is launched while one is already running, the second instance starts fresh without overwriting the primary instance's session lock.

### Session restore modes (`[session] restore`)

Configure in **Settings → Session → Restore on launch** or `~/.config/cometty/config.toml`:

| Value | Behavior |
| --- | --- |
| `"scrollback"` *(default)* | Restore window geometry, tabs, split layouts, working directories, and full scrollback contents |
| `"tabs"` | Restore window geometry, tabs, split layouts, and working directories **without** saving or replaying scrollback history on disk |
| `"off"` | Do not restore previous tabs; always start fresh and delete any saved session snapshot at quit |

## Close confirmation for running jobs

By default (`[window] confirm_close = "running"`), Cometty protects active terminal work from accidental `Cmd+W` / `Cmd+Q` presses:

- Closing a pane or tab, bulk-closing tabs, closing the window (`Cmd+Shift+W`), or quitting (`Cmd+Q` / Dock Quit) checks for active foreground jobs in the affected panes. Window close and quit also check parked tabs.
- **Idle prompts and excluded jobs don't trigger confirmation.** In **Settings → Window → Don't confirm for**, add or remove program names. The defaults are `ssh`, `mosh`, `mosh-client`, `et`, `tmux`, and `screen`. Remove all entries to restore confirmation for every detected job.
- Names match the current foreground process-group leader's executable basename exactly, including case. Use `ssh`, not `/usr/bin/ssh` or `ssh host`. Wildcards aren't expanded, and a wrapper or pipeline may have a different foreground leader. Jobs whose executable name can't be resolved are still protected.
- In `running` mode, the dialog lists only the jobs that triggered confirmation and warns if excluded jobs will also terminate. Excluding a client suppresses the warning; it doesn't keep that client connected or guarantee that work survives. Press **Enter** to confirm or **Esc** to cancel. Clicking outside leaves the dialog open and doesn't activate anything behind it.
- You can change this policy in **Settings → Window → Confirm close** (`[window] confirm_close`):
  - `"running"` *(default)* — prompt only when a non-excluded foreground job would be terminated
  - `"always"` — prompt even when idle, ignoring the exclusion list
  - `"never"` — close and quit immediately without prompting

## Automatic updates (macOS)

Cometty checks GitHub Releases for new published versions about **5 seconds after launch**. By default, the next automatic check runs **1 hour after the last check finishes**.

- **Toggle automatic checks:** Clear **Settings → Updates → Check for updates automatically** (or set `[update] enabled = false` in `config.toml`) to stop all automatic network requests.
- **Change the interval:** Set **Settings → Updates → Update check interval (hours)** (or `[update] check_interval_hours` in `config.toml`) to a whole number from **1 to 24**. The next check stays on schedule; the new interval starts when that check finishes. Set it to `24` for the previous daily cadence.
- **Manual check on demand:** Click **Settings → Updates → Check for updates** (or choose **Cometty → Check for Updates…** in the macOS menu bar) to check immediately at any time, even when automatic checks are disabled.
- **Privacy:** Each check fetches only the static `latest.json` release manifest over HTTPS from GitHub Releases, sending solely an `Accept` header and a `User-Agent` header with your Cometty version.

### In-place updates (`Cometty.app`)

When running from a writable Applications directory (such as `/Applications` or `~/Applications`), Cometty downloads and verifies the new universal archive in the background and shows a compact notice in the bottom-right corner:

1. **Downloading… / Verifying…** — Cometty streams the release archive and verifies its SHA-256 digest against the release's published checksum file.
2. **Cometty X is ready.** — Once verified and staged, click **Restart to update** to quit Cometty (saving your session normally), swap `Cometty.app` in place, and relaunch automatically—or click **Later** to dismiss the notice until next launch.
3. **Multiple windows / instances:** If another process is running from the same `Cometty.app` bundle, the notice asks you to close the other instance first before swapping the bundle.
4. **Ad-hoc signing note:** Because release builds are ad-hoc signed, macOS may re-prompt for privacy permissions you previously granted (such as Full Disk Access or folder permissions) after an update.

### Notify-only installs

If Cometty cannot update itself in place—for example, when running from a read-only volume, macOS App Translocation (launched directly from Downloads without moving to `/Applications`), `cargo install`, or Linux—the notice displays **Cometty X is available.** with a **View release** button that opens the GitHub release page.

## What's new after an upgrade {#whats-new}

The first time you launch a newer version of Cometty than the last one you ran, Cometty opens a **What's new in Cometty X** overlay window summarizing the release notes—whether you upgraded via the in-app updater, `install.sh`, or a manual build.

- **Skipped versions:** If you upgraded across multiple releases, it lists every version since the last one you ran (newest first, up to 10 releases) with a **Full changelog on GitHub** button.
- **Dismissal tracking:** Clicking **Close** (or the window's `×` button) records the current version in `${XDG_STATE_HOME:-~/.local/state}/cometty/last-version`. Quitting without closing the overlay keeps it unread so it appears again on next launch. First-ever installs and downgrades do not pop up the window.
- **Reopen anytime:** On macOS, choose **Help → What's New…** to view the release notes whenever you like.
- **100% offline:** The release notes are compiled directly from the repository's [`CHANGELOG.md`](../../CHANGELOG.md), requiring no network connection.
