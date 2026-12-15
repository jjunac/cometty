# Logs, Safety & Troubleshooting

This page explains how to inspect diagnostics with Cometty's built-in Logs viewer, details Cometty's security and privacy defaults, and lists current known limitations.

## Built-in Logs viewer

Open the in-app **Logs** window at any time with `Cmd+Shift+L` (macOS, or **Help → Logs…**) or `Ctrl+Shift+L` (Linux).

- **Recording vs. display filters:** Cometty records log events into a bounded in-memory ring buffer even while the Logs window is closed. The level and text search controls at the top of the Logs window filter what is *displayed* without discarding recorded entries.
- **Default recording scope:** By default (`[log] level = "debug"`, `[log] filter = ""`), Cometty records `cometty=debug,warn`—meaning Cometty's own subsystems log at `debug` level while third-party crates (`wgpu`, `egui`, `winit`, `glyphon`) only log warnings and errors.
- **Inspecting GPU or dependency logs:** To pull detailed graphics or windowing diagnostics into the Logs panel, set `[log] filter` in **Settings → Logs → Advanced → Filter** or `config.toml`:
  ```toml
  [log]
  filter = "cometty=debug,wgpu=debug,warn"
  buffer_lines = 5000
  ```
- **Terminal stderr logging (`RUST_LOG`):** Output printed to `stderr` when launching Cometty from a terminal is controlled independently by the `RUST_LOG` environment variable (defaulting to `error`). To silence all logging everywhere, set `[log] filter = "off"` and launch with `RUST_LOG=off`.
- **Privacy in logs:** `OSC 52` clipboard payloads are automatically redacted from logs, and long `OSC` payloads are truncated, but debug logs can still include tab titles, local file paths, and URL previews. Review copied log entries before pasting them into public issue reports.

## Safety and privacy defaults

### Clipboard access (`OSC 52`)

Terminal applications (such as `tmux`, `nvim`, or remote tools over SSH) can use `OSC 52` escape sequences to interact with your system clipboard:

- By default (`[clipboard] osc52 = "write"`), programs can **write** to your clipboard (up to 1 MiB of text), but **cannot read** from it.
- Set `osc52 = "off"` to block all application-initiated clipboard access (your own `Cmd+C` / `Cmd+V` shortcuts continue to work normally).
- Only set `osc52 = "read-write"` if you trust every program you run—including inside remote SSH sessions—not to silently read sensitive data from your clipboard.

### Local file & link opening safety

- **Remote `file://` URLs refused:** `file://` links are accepted only when the host is empty, `localhost`, or matches your local machine's hostname.
- **Executables and app bundles revealed, not launched:** Clicking an application bundle, installer, or launcher (`.app`, `.command`, `.pkg`, `.dmg`, `.desktop`, `.exe`, `.bat`, including symlinks to them) always reveals the item in Finder / your file manager (`open -R` on macOS) rather than executing it. Under the OS default opener, regular files with the Unix executable bit (`+x`) are also revealed in the file manager rather than run (when a custom `[links] file_opener` editor command is configured, regular `+x` scripts open in your editor while bundles/installers still reveal in Finder).
- **No shell interpolation:** `[links] file_opener` arguments are split directly without invoking `/bin/sh`, so filenames containing spaces or shell metacharacters cannot inject commands.

### Restored scrollback on disk

- When `[session] restore = "scrollback"` (the default), quitting Cometty writes each pane's scrollback history—which may include sensitive output printed during your session—to `${XDG_STATE_HOME:-$HOME/.local/state}/cometty/scrollback/` with owner-only file permissions (`0600` / `0700`).
- Scrollback dump files are deleted automatically once restored on the next launch, when you close every tab yourself, or when you switch `[session] restore` to `"tabs"` or `"off"`.
- If you never want terminal scrollback written to disk, set `[session] restore = "tabs"` (which still restores your tabs, split layouts, and working directories) or `"off"`.

### Input backpressure & oversized paste notices

- If a running program stops reading from its PTY and the input queue fills up—or if a single paste exceeds the in-flight input budget—Cometty displays a visible notice rather than silently dropping bytes or freezing the UI.
- An input-full or oversized-paste notice means **that input was not sent**. Wait for the program to drain input or retry with a smaller paste.

### Update verification

- Automatic updates on macOS are fetched over HTTPS from GitHub Releases and verified against the release's published SHA-256 checksum before staging. This protects against corrupted or truncated downloads, though builds are currently ad-hoc signed and not notarized. To manage updates manually, set `[update] enabled = false`.

## Known limitations

- **Bell:** The terminal bell (`BEL`) makes no sound and does not flash the viewport; instead, it triggers the attention glow on unseen tabs (or outlines an unfocused split pane).
- **Program status & notifications:** `OSC 7501` status messages display per-tab status counts rather than full text strings. Desktop notifications and terminal progress bars (`OSC 9;4`) are not implemented yet.
- **Search across wrapped rows:** Search matches within individual logical/visual rows and does not currently match queries that span across a line break (plain-text URLs and local file paths *do* join across soft-wrapped rows and TUI pane borders).
- **Font picker in Settings:** Any installed font family can be set via `[font] family` in `config.toml`; the Settings UI dropdown currently lists generic presets and reveals a text input once a custom family name is configured.
- **Split-pane hover overlays:** Link underlines, the `OSC 133` prompt-gutter tooltip, and the find bar operate on the **focused** pane; hovering an unfocused pane does not trigger link or gutter tooltips until you click to focus it.
- **Session restore:** Scrollback contents are captured on a normal quit (after a crash, tabs and split layouts restore in their saved working directories without previous scrollback text). Split-pane session snapshots use format version 2, which older Cometty releases do not read.
- **Memory budgets:** `[terminal] scrollback_lines` and `scrollback_bytes` cap scrollback storage *per pane* rather than acting as a global process RAM limit across many open tabs or large searches.
- **Prebuilt binaries:** Official prebuilt release archives currently target macOS 13+ (universal binary, ad-hoc signed); Linux users build from source with `cargo install --path . --locked`.
