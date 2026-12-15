# Welcome to Cometty

**Cometty** is a fast, GPU-accelerated terminal emulator built for everyday developer workflows—combining responsive rendering with smart tabs, background sessions, split panes, semantic shell integration, clickable links, and automatic session restore.

> **Supported platforms:** Prebuilt universal app bundle for **macOS 13+** (Apple Silicon & Intel). Builds from source on **Linux** and macOS.

## What makes Cometty different

- **Smart tabs & attention glow** — Tabs show the active command and working directory (`$command | $cwd`) or a running program's live title, support drag-to-reorder, expose live CPU and RAM usage on hover, and glow when an unseen tab needs your attention.
- **Background (parked) tabs** — Tuck long-running dev servers or file watchers out of the tab strip (`Cmd+B` / `Ctrl+Shift+B` or the hover `↓` button) into a compact tray badge, and peek at them in place without disturbing your foreground tabs.
- **Split panes** — Split any tab right or down (`Cmd+D` / `Cmd+Shift+D`) with independent shells, working directories, scrollback, and search bars. Focus, resize, equalize, or temporarily zoom any pane.
- **Shell integration (`OSC 133`)** — Jump prompt-to-prompt (`Cmd+Up` / `Cmd+Down`), inspect per-command exit-status bars in the left gutter, and select or copy a single command's output (`Cmd+Shift+A` / `Cmd+Shift+C` or quadruple-click).
- **Searchable scrollback & clickable links** — Search across your screen and history (`Cmd+F` / `Ctrl+F`) with smart-case matching, and `Cmd+Click` (macOS) or `Ctrl+Click` (Linux) URLs or local file paths—including `path:line:col` compiler errors—to open them in your browser or editor.
- **Automatic session restore** — Quit with tabs open and return right where you left off: window size and position, tab order, parked tabs, split-pane layouts, working directories, and scrollback history are restored on next launch.
- **Live settings & built-in themes** — Switch between five built-in color themes (**tokyo-night**, **vscode**, **tomorrow-night**, **neovim**, and **iterm**), tweak preferences live in the Settings dialog (`Cmd+,` / `Ctrl+,`), and inspect diagnostics in the built-in Logs viewer (`Cmd+Shift+L` / `Ctrl+Shift+L`).

## Explore the user guide

### Getting started

- **[Installation & Launching](installation.md)** — One-line macOS install, manual downloads, building from source on Linux, login-shell behavior, and CLI flags.

### Features & workflows

- **[Tabs, Background Tabs & Split Panes](tabs-and-panes.md)** — Tab titles, hover tooltips, program status badges (`OSC 7501`), parking background tabs, and working with split panes.
- **[Scrollback, Search & Clickable Links](search-and-links.md)** — Navigating history, mouse selection modes, smart-case search, and configuring `[links] file_opener` for your editor.
- **[Shell Integration (`OSC 133`)](shell-integration.md)** — Setting up semantic prompts in `zsh`, `bash`, `fish`, or Starship for prompt jumping, exit-status gutter bars, and single-command output copy.
- **[Themes, Fonts & Appearance](themes-and-appearance.md)** — Color themes, font families and temporary zoom, cursor shapes and idle blink timeout, and tab bar / scrollbar styling.
- **[Sessions, Updates & What's New](sessions-and-updates.md)** — Session restore modes, close confirmation for running processes, automatic macOS updates, and the post-upgrade changelog window.

### Reference & troubleshooting

- **[Performance Benchmarks](performance.md)** — Cross-terminal macOS results against Terminal.app, iTerm2, Ghostty, and kitty: startup, idle CPU and energy, throughput, memory, and key-to-pixel latency.
- **[Keyboard & Mouse Shortcuts](shortcuts.md)** — Complete shortcut tables for macOS and Linux, mouse modifiers, customizing keybindings, and the macOS menu bar.
- **[Configuration Reference](configuration.md)** — Every `config.toml` section, key, default value, and live Settings UI behavior.
- **[Logs, Safety & Troubleshooting](troubleshooting.md)** — Using the in-app Logs viewer, clipboard and local-link safety defaults, and known limitations.
