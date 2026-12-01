# Roadmap

Planned and proposed work. **Nothing on this page is implemented** unless it says
so; when an item ships, move its design to the relevant subsystem page and its
user-facing behavior to the [README](README.md), then delete it here. Known
storage/latency gaps live in [memory](docs/memory.md#remaining-limits-and-follow-up-work).

## Top priorities (ranked by user value)

1. **Split panes** — Horizontal and vertical splits, resizing, navigation, and pane zoom. Currently strictly one terminal per tab; removes the need for `tmux` to view logs or tests alongside an editor/agent while keeping native scrollback, search, and selection.
2. **Multi-window support** — Independent windows (`Cmd+N`), tab tear-off/merge across windows, and shared session/update coordination. Currently single-window (`App` owns one window); essential for multi-monitor setups and macOS Spaces.
3. **Non-destructive line reflow on resize** — Reflow wrapped lines across live rows and scrollback when resizing or zooming (`Cmd++`/`Cmd+-`). Currently shrinking truncates text destructively and widening never unwraps it.
4. **Shell integration (`OSC 133`)** — Interpret semantic prompt marks for prompt-to-prompt jumping, single-command output selection/copy, exit-status indicators, and cleaner prompt-vs-job tracking (complementing OSC 7501).
5. **Full custom keybindings & macOS `option-as-alt`** — Arbitrary action/chord remapping and custom escape/text bindings beyond `[input]` shortcut letters and modifier toggles, plus a `left`/`right`/`off` macOS Option setting (currently Option always emits `ESC`, blocking composed symbols like `{ } [ ] | \ ~ @` on non-US layouts).
6. **Custom themes, light mode & window appearance** — Built-in light themes, custom palette overrides in `config.toml`, automatic OS Light/Dark switching, and background opacity/blur/padding (currently 5 hardcoded dark themes only).
7. **Native OS notifications & progress bars (`OSC 9;4`)** — Desktop notifications (macOS Notification Center / Linux) and optional audible/visual bell when unseen tabs or agents finish while Cometty is hidden, plus `OSC 9;4` progress indicators on tabs or the Dock icon.
8. **Kitty keyboard protocol (`CSI u` / `modifyOtherKeys`)** — Disambiguated key encoding (`Ctrl+I` vs `Tab`, `Ctrl+Shift+…`, `Shift+Enter`, key releases) for modern TUIs like Neovim, Helix, Zellij, `tmux`, and AI coding CLIs.
9. **Upgraded search & keyboard copy mode** — Regex search, explicit case toggle, and matching across wrapped rows (currently literal smart-case per row), plus keyboard-driven Vi copy mode, Quick-Select hints, and rectangular selection.
10. **Typography polish** — Opt-in OpenType programming ligatures (currently disabled), true curly/dotted/dashed underlines for LSP diagnostics (currently painted as plain straight lines), and an installed system-font picker in Settings.

## Quick wins & smaller improvements

- **Close confirmation for running jobs** — Optional guard on `Cmd+W` / `Cmd+Q` when an active foreground process (SSH, build, editor, agent) would be killed.
- **Drag-and-drop files onto the terminal** — Handle dropped files to insert shell-escaped paths directly into the active shell.
- **Live `config.toml` hot-reload** — Reload external config file edits without restarting Cometty.

## Further exploration & longer-term

- **Tabs & layouts** — Vertical tab bar; explore a sub-tab system as an alternative or complement to split panes.
- **Session restoration** — Per-tab shell command history (later).
- **Inline terminal graphics** — Kitty Graphics Protocol and/or Sixel for inline image and chart previews (`yazi`, Neovim, `timg`/`chafa`, AI CLI tools).
- **Power-user navigation** — Quick Terminal (global drop-down hotkey) and a searchable Command Palette (`Cmd+Shift+P`).
- **Distribution** — Apple notarization (eliminates Gatekeeper prompts and macOS privacy-permission resets after updates), Homebrew cask, and prebuilt Linux packages.
