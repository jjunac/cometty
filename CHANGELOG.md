# Changelog

Release notes for every Cometty version, newest first. `scripts/release.py` adds each entry in the release commit, and the app embeds this file to show what changed after an upgrade (`docs/guide/sessions-and-updates.md#whats-new`).

## 0.4.1 - 2026-12-17

### Features

- make the update check interval configurable (d49bc14)
- add close confirmation exclusions (ssh, mosh, tmux, ...)' (1740032)
- broaden double-click selection and save only config overrides (7fb7790)

### Bug Fixes

- restore mouse interaction across terminal overlays (eb3fdbd)

### Other Changes

- Create LICENSE (01f6c2b)

<details>
<summary>Maintenance</summary>

- **docs:** add benchmark charts and polish the site theme and navigation (6527c04)
- **docs:** favicon (85a0308)
- **ci:** deploy VitePress docs with Cloudflare Workers (13fc12d)
- **docs:** move benchmarking to the user docs (0bf21e1)
- **docs:** introduce VitePress user doc site + retructuring of the doc (0b35654)
- **docs:** update benchmark data (db6f0e9)
- **refactor:** unify settings metadata and split core modules (43c4053)

</details>

**Full Changelog**: https://github.com/jjunac/cometty/compare/v0.4.0...v0.4.1

## 0.4.0 - 2026-12-02

### Features

- popup with changelog on restart after update (caf8c2a)
- add pane splitting to tabs (f5cea82)
- add OSC 133 shell integration with prompt navigation, output copy, and exit indicators (bf8a524)
- add non-destructive line reflow across live rows and scrollback on resize (bc528c3)
- add Chrome-style tab hover tooltip with command, CPU, and RAM usage (356ab0e)
- add close confirmation modal for running foreground jobs (ee42611)

### Bug Fixes

- inset lone-tab park button from left edge (53e4ffa)

<details>
<summary>Maintenance</summary>

- **docs:** sync documentation, comments, benchmark scripts, and tab invariants with codebase (0af3e48)

</details>

**Full Changelog**: https://github.com/jjunac/cometty/compare/v0.3.5...v0.4.0

## 0.3.5 - 2026-12-01

### Features

- make bold_is_bright a global theme setting enabled by default (a7d58f4)
- unify theme management by centralizing theme definitions and removing duplication (PR #2 by @sephizack)
- add neovim and iterm themes with bold color promotion (PR #2 by @sephizack)

<details>
<summary>Maintenance</summary>

- **build:** credit external contributors inline in generated release notes (be7d0b7)
- **ci:** run verify and release workflows on a single macOS runner with multi-target cargo build (d63865e)

</details>

**Full Changelog**: https://github.com/jjunac/cometty/compare/v0.3.4...v0.3.5

## 0.3.4 - 2026-11-30

### Features

- add session-only font zoom functionality (1dcbf8a)

### Bug Fixes

- fetch update metadata from a release latest.json manifest to avoid GitHub API 403 rate limits (dbf40cd)
- support Ctrl/Cmd+click on multi-line wrapped and TUI links (b257e41)

<details>
<summary>Maintenance</summary>

- **ci:** parallelize verify and release workflows for faster GitHub Actions runs (a959f8c)

</details>

**Full Changelog**: https://github.com/jjunac/cometty/compare/v0.3.3...v0.3.4

## 0.3.3 - 2026-11-30

### Features

- add macOS Shell, Edit, View, Window, and Help menus (0e9e675)
- add 1-click theme selector and live preview in Settings (cbf4a92)
- add right-click context menu for tab bar actions (3a97b59)
- cap settings window size on large screens (ac45074)
- add Cmd+W / Ctrl+Shift+W shortcut to close the current tab (5124af8)
- add manual check for updates button in settings (e1e1967)

### Bug Fixes

- resolve cell and pen colors dynamically so theme changes apply to open tabs (881ce27)

<details>
<summary>Maintenance</summary>

- **build:** add interactive arrow-key version picker with inline custom input (b04d3e7)

</details>

**Full Changelog**: https://github.com/jjunac/cometty/compare/v0.3.2...v0.3.3

## 0.3.2 - 2026-11-27

### Features

- add native macOS Liquid Glass app icon (3d5783c)

**Full Changelog**: https://github.com/jjunac/cometty/compare/v0.3.1...v0.3.2

## 0.3.1 - 2026-11-26

### Features

- add macOS curl installer and wire script tests into verify (525a8e1)

<details>
<summary>Maintenance</summary>

- **docs:** simplify README for new users and add user guide and CONTRIBUTING.md (cdd3c22)

</details>

**Full Changelog**: https://github.com/jjunac/cometty/compare/v0.3.0...v0.3.1

## 0.3.0 - 2026-11-24

### Features

- support file:// links and local paths on Cmd/Ctrl+click with safety guardrails (6d8d5aa)
- track OSC 7501 status (used by opencode) to display status is tab bar (2adc160)

### Bug Fixes

- encode SGR mouse release button and suppress same-cell drag jitter (3f9fd64)

<details>
<summary>Maintenance</summary>

- **build:** add ANSI markdown renderer and streamline release script steps (fc01224)
- **build:** migrate release script to Python with conventional-commit changelogs and direct GitHub publishing (7ede14e)

</details>

**Full Changelog**: https://github.com/jjunac/cometty/compare/v0.2.0...v0.3.0

## 0.2.0 - 2026-11-17

### Features

- auto-update system (dee3749)
- improvements for the background tabs (b58c2f6)
- support for background tabs (2fca4d0)
- tab reordering + minor ui improvement (476b3a4)
- stop the cursor blink when unfocused or inactive (9f4e10c)

### Performance & Memory

- retain background cell geometry across frames (3b8db11)
- convert background colors through an sRGB table, lazily (95db533)
- repaint pointer motion only when chrome changes (96dd6c1)
- make PTY child supervision event-driven (9222512)
- add idle CPU and wakeup diagnostics (c0b0f78)
- make scrollback more compact (28d9a69)

<details>
<summary>Maintenance</summary>

- **build:** fix CI (17a71c5)
- **build:** improve releasing script (9af22db)
- **docs:** record the dropped egui-reuse measurement (a6db46e)

</details>

**Full Changelog**: https://github.com/jjunac/cometty/compare/v0.1.1...v0.2.0

## 0.1.1 - 2026-10-28

### Performance & Memory

- improve visible terminal throughput (905a812)

<details>
<summary>Maintenance</summary>

- **docs:** update benchmark data following perf improvement (03b959f)
- **docs:** add benchmark compared to other terms (a6d04f7)

</details>

**Full Changelog**: https://github.com/jjunac/cometty/compare/v0.1.0...v0.1.1

## 0.1.0 - 2026-10-26

### Features

- improve session restoration with scrollback (06a3e0a)
- session restoration on reopening (tabs + cwd) (7a23d19)
- regex to match word when double click to select (389d550)
- double click on empty chrome maximise the window (9306b0b)
- hyperlinks + clipboard + URL hint + open (e1e20a9)
- implement ctrl+f (cfee4c8)
- dynamic tab title (09217a1)
- add debug UI (330effd)
- tab switching (d8f1441)
- Full SGR: dim / italic / inverse / strike / overline, underline styles (472960f)
- char ops + queries (d711fc8)
- app icon (4593590)
- mouse reporting (1000/1002/1003/1006-SGR) + focus (1004) + synced output (2026) (2e66366)
- setting ui (28ffa96)
- exit behavior: last shell exit closes the window, other exits close just that tab (c87c3c1)
- scroll regions (`CSI r`), origin / insert / auto-wrap modes (da42bbe)
- unicode: double-width / emoji / combining chars (9358390)
- consistent erase semantics (d46c17c)
- underline rendering + cursor shape + simplify the platette (b4e3ed3)
- merge tab bar with title bar on macos (ca64f99)
- tab system (f2fc043)
- selection + copy paste (555bf40)
- display scrollbar (9a3cf1e)
- scrollback (c6ecb88)
- alt screen (1608d21)
- very basic terminal (2b6b27c)

### Bug Fixes

- quotes bug + useles scrollbar is tabs + change shortcur find on macOS (6a058d1)
- some glyphs were not monospaced (a58d76d)
- now recognize shift+tab, quotes, etc... (3f4374e)
- various little fixes (1c2d5fd)
- simply display title when single tab (a700848)
- fix egui laggyness (caused by event loop issue) (7c6d35e)
- no more pink artefact in fullscreen (macos) (ab7115d)
- block glyph now fill the whole cell (7652ac5)
- better handling of HiDPI display (33ac8e7)

### Performance & Memory

- stream scrollback dumps into replay (fdbf3cd)
- share one event-loop proxy instead of cloning per tab (0e1c538)
- stop idle event-loop spin from per-turn proxy clones (35c77e0)
- packing of history lnes for lower memory footprint (52418f9)
- fix allocation on failed frame (0e49264)
- OSC memory bounds only (227b65c)
- PTY lifecycle repair (73ec1d2)
- bound history, logs, saves, and PTY input (e06f621)
- reduce text rendering cost and add fair PTY scheduling (8914ca6)
- remove idle repaints and per-character allocations (bd562f5)
- introduce log to monitor slow input keys (6b37378)
- minor improvements (9deb3f4)
- reduce icon size (memory optim) (bbc9dcf)

<details>
<summary>Maintenance</summary>

- **build:** Makefile + better release script (be233eb)
- **build:** add macOS app bundle and release workflow (556d2cd)
- **docs:** record long-session stress measurements (2744212)
- **docs:** replace studies with current architecture references (a9ea1a5)
- **refactor:** extract all the values that can be config (776f4a2)
- **refactor:** split the god files/functions (aba7907)

</details>
