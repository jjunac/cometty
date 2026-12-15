# AGENTS.md

Single-binary Rust terminal emulator (`cometty`), edition 2024. Start with the
[documentation index](docs/README.md) and read the relevant subsystem page before
changing its invariants. Keep model state in `app/`/pure helpers and widgets in
`renderer/`; the window, renderer, clipboard, and active-view snapshot are shared,
while terminal/history/transport/search are per-tab.

## Commands and verification

```sh
cargo test --locked --workspace
sh -n install.sh
python3 -B -m unittest discover -s scripts -p 'test_*.py'
cargo check --locked
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo fmt --all --check
git diff --check
```

`make verify` runs that routine; `make help` lists build, benchmark, probe,
profiling, packaging, and dependency targets.

CI runs Rust tests, script tests, Clippy (`-D warnings`), and rustfmt on macOS.
A separate `docs` workflow builds the VitePress site and validates the
Cloudflare Workers config when `docs/**` changes. Ordinary tests are
headless-safe; Unix PTY lifecycle tests spawn and clean up local children.
Six ignored probes need explicit opt-in; two require a working GPU. See
[development](docs/dev/development.md) and [performance](docs/dev/performance.md).

`cargo run` launches the GUI and requires a display/GPU—do not run it headless.
`cargo build`/`check`/ordinary tests do not require a live graphics device, though
platform development libraries are needed to compile. Do not equate mocked frame
tests or headless timings with native-memory, GUI-latency, or energy verification.

## Where to work

| Area | Entry points | Design reference |
| --- | --- | --- |
| Event loop / settings / logging / session | `src/main.rs`, `src/app/{mod,scheduling,persistence,session}.rs`, `src/{logbuf,logging,session}.rs` | [Architecture](docs/dev/architecture.md) |
| Config model / Settings panel | `src/config.rs` (`#[setting]`-annotated sections), `src/settings_meta.rs`, `libs/cometty-macros/`, `src/renderer/settings_ui.rs` | [Settings metadata](docs/dev/architecture.md#settings-metadata) |
| Parser / grid / history | `src/term.rs`, `src/term/parser.rs`, `src/grid/`, `src/progstatus.rs` (OSC 7501), `src/prompt.rs` (OSC 133) | [Terminal model](docs/dev/terminal.md) |
| Transport / shutdown | `src/pty.rs`, `src/pty/`, `src/app/pty_io.rs` | [PTY lifecycle](docs/dev/pty.md) |
| Text / GPU / chrome | `src/renderer/`, `src/theme.rs`, `src/scrollbar.rs`, `src/tabbar.rs` | [Rendering](docs/dev/rendering.md) |
| Release / macOS bundle | `install.sh`, `scripts/release.py`, `scripts/bundle-macos.sh`, `packaging/macos/`, `.github/workflows/release.yml`, `CHANGELOG.md` (written by `release.py`, embedded in the binary) | [Development](docs/dev/development.md#releasing) |
| What's new after an upgrade | `src/whatsnew.rs`, `src/app/whatsnew.rs`, `src/renderer/whatsnew_ui.rs` | [Architecture](docs/dev/architecture.md#whats-new-after-an-upgrade) |
| Input / search / links / titles | `src/app/{keyboard,search,links,confirm}.rs`, `src/app/{mouse,tab}/`, pure `src/{input,search,selection,procinfo}.rs`, `src/links/` | [Interaction](docs/dev/interaction.md) |
| Split panes | pure `src/panes.rs`, `src/app/panes.rs`, `src/renderer/pane_slot.rs` | [Split panes](docs/dev/interaction.md#split-panes), [rendering](docs/dev/rendering.md#split-panes) |
| Storage limits / diagnostics | History, input, parser, search and renderer ownership | [Memory](docs/dev/memory.md), [profiling](docs/dev/performance.md) |
| Idle CPU / wakeups / energy | `src/perf.rs` counters, `scripts/compare/idle-probe.py` (`make bench-idle`) | [Idle CPU and energy](docs/dev/idle.md) |
| Auto-update / install | `src/update/`, `src/app/update.rs`, `src/renderer/update_ui.rs` | [Updates](docs/dev/update.md) |

## Critical invariants

- **Terminal:** preserve `feed`'s parser swap, pending-wrap Unicode/lead/continuation
  semantics, and BCE `erase_cell()` versus structural `blank_cell()` fills. OSC 8
  state is outside `Pen`; SGR reset must not clear it. Keep inspection/test helpers
  marked `#[allow(dead_code)]`, rather than removing them as cleanup.
- **OSC:** bound wire input before vte accumulation (2 MiB); overflow dispatches
  no prefix. Any ESC ends OSC and starts the next escape; `0x9c` is data there.
  Release exceptional >64 KiB buffers only at safe boundaries. Keep handler
  preflights, final-UTF-8 clipboard cap, redaction, and split/allocation regressions.
  OSC 7501 checks length before copying and validates a whole report before any
  record changes; its `?` reply never echoes report data; RIS/replay clear records.
  OSC 133 parses borrowed fields with zero allocations (bounded param scan),
  ignores alt-screen marks, caps retained `CommandMark`s at 4,096, bumps view
  (not content) versions, expires OSC 7501 job-scoped records on primary `A`/
  post-`C` `D`, and clears on RIS/replay.
- **Panes:** a tab owns a `PaneTree` plus `Pane`s; pane IDs share the tab-ID
  counter (a tab's first pane takes the tab ID). `Tab` derefs to the focused pane
  (or `input_target` during a wheel handler, always cleared), so reach every pane
  explicitly in drains, resizes, snapshots, config applies, and session saves.
  Size panes only through `PaneGeometry`/`clamp_grid_size`; zoom hides panes but
  never resizes them. Drain fairness is per tab then per pane (`pane_order`); a
  tab visit is empty only when all its panes are. Keep the session version, tree
  validation (counts, depth, finite ratios, 16-pane cap), unique dump names, and
  the idle-slot bound. Dimming goes through `Theme::pane_dim_pct`, not alpha.
- **Attention:** only unseen tabs (`index != active || !focused`) glow; every
  view path goes through `App::tab_seen`. A settled glow schedules no frames.
- **History:** never eagerly rewrite sealed payloads on resize/theme switch or decode
  all history for a scan. History stores unwrapped logical lines (capped at 16,384
  cells / `BATCH_BYTES` per line) and projects visual rows lazily for the current
  width; primary-screen resize/zoom reflows non-destructively across live rows and
  scrollback (keeping alternate screens un-reflowed), and structural padding uses
  semantic `Color::Default` (following the active theme). Compaction preserves IDs;
  recycling changes them. Charge capacities/dead prefixes/suffixes/pools, cap stored
  logical lines and retained bytes, release all on clear/zero caps, and rebase
  selection/search through `history_dropped` (in visual rows).
- **Scheduling/input:** keep fair order and one shared drain budget per turn;
  parsing/replies/exits progress independently of presentation. Input admission is
  nonblocking and capacity-accounted through in-flight writes. Preserve reply
  headroom/progress wakes, FIFO paste transactions, and visible rejection notices.
- **macOS launch:** a bundled `.app` keeps its Info.plist Dock icon; the embedded
  128px PNG is only for unbundled runs. The default shell gets `-l` only when
  launched from the bundle; explicit `[shell] shell` stays verbatim.
- **Shutdown:** tab close cancels unsent input; ordinary sender drop drains it.
  Unix poll cancellation cannot be replaced by a stop flag/cross-thread fd close.
  Never wait/kill synchronously/join live workers on the UI thread. The supervisor
  owns children until reaped; never signal a cached PID afterward or recursively
  hunt detached descendants. Preserve data-before-Exit and the shared exit deadline.
  Start workers with `Startup::spawn_worker`; close requests and worker exits must
  publish under the supervisor's queue lock before notifying, because it waits
  without a timer unless a job is closing or has an unjoined/unreaped finished worker.
  Update jobs instead run as unsupervised detached threads (no `spawn_worker`).
- **Updater:** update workers are never joined; `ConfigSaver` stays the only config
  writer. The install job swaps only when no other instance of the bundle runs; a
  failure returns to the Ready notice with its reason. The relaunch is the last
  step of `exiting()`, after the session save and lock release. Delete only
  derived sibling paths. Tests never touch the network.
- **GPU:** all frame writes/submissions use `renderer::frame`'s returned-outcome
  boundary. Mark upload calls before partial-failure dependencies; flush pending
  uploads on a live-device skip/error and free textures after submission. Keep
  atlas pins on preparation reuse. Device loss stops work/retries until restart.
- **Geometry:** use `app::geometry::clamp_grid_size` for window/Grid/PTY limits;
  preserve device-pixel shared edges, linear-light colors, highlight ordering, and
  the deliberate macOS fullscreen one-pixel crop.
- **Focus/repaint:** terminal-owned Tab bypasses egui; chrome stays non-focusable.
  Route IME commits under the same ownership policy and reassert terminal IME after
  text fields release it. Forward egui's input repaint response for non-pointer
  events (never `RedrawRequested` or `CursorEntered`) and root repaint delays;
  idle must remain reactive. Pointer motion (`CursorMoved`/`CursorLeft`) repaints
  only per `app::mouse::pointer_repaint`: during native tab-strip capture or while
  egui uses the pointer, on any move over the find bar, popover, tab context menu,
  scrollable confirmation job list, or an open panel, when the hovered
  tab/×/↓/+/background tray/visible scrollbar changes, when the hovered
  update-notice, confirmation-modal, or left prompt-gutter mark target changes,
  and once on leaving chrome.
  Coalesce unpainted motion in egui's pending input; selection drags, link cursors
  and mouse reports keep their own paths.
- **Search/links:** search opens/re-focuses after the settings guard; navigation
  precedes egui consumption and closing surrenders focus. Cache by content/row
  identity, never scroll on background refresh. Modifier-only hints must repaint;
  open links before mouse reporting. Preserve URI allowlisting and clipboard-read
  opt-in. See interaction docs for tab-label literal/OSC 7 precedence rules.
- **Settings model:** a config field's `#[setting]` attribute is its only
  default/range/options/label source; the panel, load repair, and reset all
  read the derived typed `ROWS`. Never re-list fields by hand or add
  string-keyed lookups; bespoke widgets go through `Custom` rows.
- **Settings/logs:** `ConfigSaver` is the sole ordered writer; preserve debounce,
  generation checks, atomic replacement, shutdown flush, and GUI/CLI precedence.
  Unrelated chrome/input edits must not flush shaping caches. Keep record/display
  filters separate, target-scoped recording independent of `RUST_LOG`, ID-only
  incremental log indexing outside the lock, fixed-height rows, and no closed-panel
  ring lock.
- **Session:** exit-time work belongs in `exiting()` (macOS Cmd+Q never returns
  from `run_app`). Tabs open at exit save; none left after a spawn removes; only
  the lock holder touches the snapshot; writes/removals share one ordered queue.
  Restore shell cwds from the kernel, not OSC 7. Scrollback dumps are captured
  only at quit, written before the snapshot commit and pruned after it; replay
  discards replies/clipboard requests.
- **Single source of truth:** avoid introducing unnecessary duplication
  (parallel lists, mirrored constants, or copied logic across modules); derive
  shared catalogs and metadata from one canonical definition (e.g.
  `Theme::all()` for CLI, Settings, and native menu items).

## Documentation contract

- `README.md` is **for users only**: concise overview, quick install, highlights,
  shortcuts, basic configuration, and key safety/limitation notes. Put detailed
  user workflows in `docs/guide/` (all config keys in `docs/guide/configuration.md`),
  and source-build/contributor onboarding in `CONTRIBUTING.md`. No source maps,
  dependency-stack explanations, internal algorithms, test commands, or
  contributor/agent guidance in `README.md`.
- **Keep user docs and dev docs in sync:** Any user-visible behavior, workflow,
  keyboard/mouse shortcut, CLI flag, UI control, or configuration change must be
  reflected in the user documentation (`docs/guide/`), just as any technical,
  architectural, limit, cache-key, or ownership change must be reflected in the
  developer documentation (`docs/dev/`).
- Maintain architecture rationale and implementation details in `docs/dev/`; keep
  AGENTS.md a short working map plus high-risk rules, not a duplicate manual.
- Explicitly distinguish implemented behavior, open work, modeled tests, and
  measured results. Do not bring back chronological studies or stale before/after
  tables as current guarantees. [Memory](docs/dev/memory.md) lists unresolved
  bounds; compact history is not an application RAM limit, and full-history
  search is still synchronous.
