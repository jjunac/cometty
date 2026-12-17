# Architecture

cometty is a single Rust binary (edition 2024). The UI thread owns terminal
state and rendering; background workers handle PTY I/O, child lifecycle,
configuration writes, and update checks. Model helpers remain usable without a
display or GPU.

## Ownership and module boundaries

```text
App
├── shared Window, Renderer, clipboard, Config, settings and log panels
├── shared native tab-strip pointer capture / drag-preview state
├── shared viewport snapshot (only the active view)
├── ConfigSaver → ordered background writer
├── SessionState → session lock + SessionSaver (ordered background writer)
├── UpdateController → mode, state, check schedule, detached update-job channel
└── tabs: Vec<Tab>
    ├── stable session ID (independent of its vector index)
    ├── PaneTree → split tree of pane IDs, focus, zoom (pure, `panes.rs`)
    └── panes: Vec<Pane>
        ├── stable session-unique ID (a tab's first pane takes the tab's ID)
        ├── Terminal → bounded parser + Grid → live/alternate cells + history
        ├── PtySession → output channel + input queue + lifecycle control
        └── selection, search, link hints, scrollbar, title facts, sync state

Process-wide services: logger/log ring and PTY child/worker supervisor
```

The renderer, font system, and glyph atlas are **not per-tab**; the snapshot and
shaped text are per visible pane. Terminal contents, transport queues, history, and
search results are per-pane (a tab with no splits has one).
This distinction matters when diagnosing memory or invalidating shared caches.

| Source | Responsibility |
| --- | --- |
| [`main.rs`](../../src/main.rs) | CLI, startup, winit `ApplicationHandler`, event-loop deadlines, final shutdown |
| [`app/mod.rs`](../../src/app/mod.rs) | App state, cross-subsystem settings application, save/result servicing |
| [`app/tab/`](../../src/app/tab), [`app/tab_hover.rs`](../../src/app/tab_hover.rs), [`app/confirm.rs`](../../src/app/confirm.rs) | Tab ownership, spawn/switch/close/reorder, hover-card state & process sampling, close-confirmation policy/reconciliation, title facts, selection rebasing |
| [`session.rs`](../../src/session.rs), [`app/session.rs`](../../src/app/session.rs) | Session snapshot format/validation; snapshot, restore, and exit decision |
| [`panes.rs`](../../src/panes.rs), [`app/panes.rs`](../../src/app/panes.rs) | Split tree, layout, navigation, resize, zoom (pure); pane geometry, commands, hit-testing, divider drag; see [interaction](interaction.md#split-panes) |
| [`app/keyboard.rs`](../../src/app/keyboard.rs), [`app/mouse/`](../../src/app/mouse/) | Input dispatch, local shortcuts/selection, terminal reporting; mouse handling splits into hover, press routing, reporting, selection and wheel modules |
| [`app/pty_io.rs`](../../src/app/pty_io.rs), [`app/scheduling.rs`](../../src/app/scheduling.rs) | Output drain, fair shared budget, resize, visual wake decisions |
| [`app/redraw.rs`](../../src/app/redraw.rs) | Snapshot/highlight gathering, render call, returned UI actions |
| [`term.rs`](../../src/term.rs), [`grid/`](../../src/grid), [`progstatus.rs`](../../src/progstatus.rs) | Escape interpretation, terminal storage, and OSC 7501 program status; see [terminal model](terminal.md) |
| [`pty.rs`](../../src/pty.rs), [`pty/`](../../src/pty) | Transport and child/worker lifecycle; see [PTY design](pty.md) |
| [`renderer/`](../../src/renderer) | wgpu submission, glyphon/cosmic-text, egui chrome; see [rendering](rendering.md) |
| [`input.rs`](../../src/input.rs), [`search.rs`](../../src/search.rs), [`selection.rs`](../../src/selection.rs), [`links/`](../../src/links) | Key/mouse encoding, matching, coordinate mapping, selection extraction, URI validation |
| [`config.rs`](../../src/config.rs), [`theme.rs`](../../src/theme.rs) | Typed settings/defaults and resolved colors |
| [`update.rs`](../../src/update.rs), [`update/`](../../src/update), [`app/update.rs`](../../src/app/update.rs), [`renderer/update_ui.rs`](../../src/renderer/update_ui.rs) | Release checks, staging, the in-place install, and the update notice; see [updates](update.md) |
| [`whatsnew.rs`](../../src/whatsnew.rs), [`app/whatsnew.rs`](../../src/app/whatsnew.rs), [`renderer/whatsnew_ui.rs`](../../src/renderer/whatsnew_ui.rs) | Embedded `CHANGELOG.md`, the show/record rule and last-seen marker, and the post-upgrade window; see [What's new](#whats-new-after-an-upgrade) |
| [`logbuf.rs`](../../src/logbuf.rs), [`logging.rs`](../../src/logging.rs), [`perf.rs`](../../src/perf.rs) | Bounded logs and opt-in aggregate diagnostics |
| [`tabbar.rs`](../../src/tabbar.rs), [`scrollbar.rs`](../../src/scrollbar.rs), [`pane_icon.rs`](../../src/pane_icon.rs) | Testable chrome geometry and animation decisions; shared pane-layout menu glyphs |
| [`procinfo.rs`](../../src/procinfo.rs), [`app/menu.rs`](../../src/app/menu.rs), [`menu.rs`](../../src/menu.rs), [`icon.rs`](../../src/icon.rs), [`platform.rs`](../../src/platform.rs), [`platform/titlebar.rs`](../../src/platform/titlebar.rs), [`platform/terminate.rs`](../../src/platform/terminate.rs) | Best-effort OS integration, macOS menu bar model/adapter, launch-context detection, app-owned macOS titlebar gestures, and Dock/Cmd+Tab termination guard |

Panel state belongs in `app/`; egui widgets belong in `renderer/`. Platform
clipboard access stays in the app, not in the terminal parser.

## Output and input flow

```text
child → PTY reader → bounded/coalesced output channel
  → fair UI drain → Terminal::feed → Grid mutation
  → parser replies / clipboard requests / title-fact refresh
  → redraw if active contents or displayed chrome changed

visible redraw → apply pending resize → bounded drain → sync check
  → search and link views → row-keyed shared snapshot
  → text diff/layout → egui → surface acquisition → GPU work → present

key / IME / paste → ownership + shortcut policy → encoded bytes
  → nonblocking input admission → ordered writer → child
```

Parsing, searching, snapshot copying, text layout, and painting still run on the
UI thread. Worker I/O does not make those operations asynchronous. The drain
budget is cooperative, not an end-to-end latency guarantee.

## Decisions that shape the event loop

| Decision | Rationale and required behavior |
| --- | --- |
| Sleep when idle (`Wait`/`WaitUntil`) | Do not introduce permanent polling to improve throughput or animation. Wake only for input, queued work, or an actual deadline. |
| One shared event-loop proxy | `App` holds one `Arc<EventLoopProxy>`; wakers clone the `Arc`. On macOS (winit 0.30) every proxy clone wakes the loop and registers a run-loop source that is never removed, so per-turn paths must not create or clone a proxy (a per-turn clone once kept idle at 100% CPU). |
| Separate parsing progress from presentation | Occlusion, selection dragging, synchronized output, and hidden cursors must not strand bytes, replies, or exits. |
| One drain allowance per event-loop turn | `new_events` resets it; user-event, redraw, and pre-wait drains share the allowance. Fair order survives exhaustion and tab removal. |
| Defer resize until redraw | Coalesce window events; update renderer, terminal, then PTY before feeding that visible frame. All tabs use the same geometry clamp. |
| Use explicit visual deadlines | Cursor blink, scrollbar fade, egui animations, trailing search refresh, and transient surface recovery do not depend on each other. |
| Separate visual and content invalidation | Cursor/view changes may repaint without rescanning history or reshaping identical text. Cache keys also need session/row identity and layout inputs. |

Known occluded, minimized, and zero-sized windows skip visual preparation while
transport continues. A blinking cursor needs a timer only when enabled, visible
at the live bottom, not presentation-suspended, in a focused window, and within
`cursor.blink_timeout_ms` of the last keyboard, IME, or paste input or regained
focus. The timeout adds no timer: it is checked when the loop next runs,
normally at the next blink tick. Stopping in the hidden phase requests one frame
so the cursor shows again; input and regained focus restart the blink with its
visible phase. An unfocused window draws a steady cursor, hollow for the block
shape. Together with event-driven PTY supervision, a quiet window has no
periodic wakeup; see [idle CPU and energy](idle.md). A settled scrollbar requests
no immediate frame; a pending fade schedules its deadline, and a changing opacity
requests animation frames based on elapsed time.

Output-driven presentation has its own coalescing deadline, separate from the
unchanged 256 KiB / 4 ms per-turn parsing allowance. Ordinary output is capped at
60 frames/s; after an expensive frame it leaves up to one measured frame's UI
cost (maximum 50 ms) before another output frame. Parsing continuations still
wake immediately while work remains. Keyboard/paste echo urgency and explicit
input/chrome/resize redraws bypass output pacing. A frame's own drain does not
request a redundant successor. The deadline exists only for dirty pending output,
so final output is presented without a permanent idle timer. Sync-output guards
and transient GPU recovery still apply; no GPU lifetime boundary is bypassed.

egui repaint requests have two paths, both required:

- Forward `EventResponse::repaint` for input events, **except**
  `RedrawRequested` (which would create a loop) and pointer motion.
- Forward the root viewport's `repaint_delay` from the overlay through
  `RenderOutput` to `App::egui_repaint_at`; `Duration::MAX` means no wake.
  Update the scrollbar **before** `end_pass` so its request belongs to this pass.

egui-winit asks for a repaint on every `CursorMoved`, `CursorEntered`, and
`CursorLeft`; forwarding those redrew the whole window for each mouse event.
`CursorEntered` therefore suppresses egui's repaint response without invoking
`pointer_repaint`, while `CursorMoved` and `CursorLeft` request a frame only
when chrome under the pointer can look different (`app::mouse::pointer_repaint`):

- while a native tab-strip press captures the pointer, or egui uses it (a
  scrollbar-thumb or panel drag);
- on every move over the find bar, background-tray popover, tab context menu, a
  scrollable close-confirmation job list, or while a settings or log panel is
  open (their widgets, popups, and tooltips have their own hover states);
- when the hovered element changes among a tab, its close `×` / park `↓`, the
  `+` button, the background-tray badge, the visible scrollbar track, a marked
  prompt row in the left exit-status gutter (`ChromeHover::PromptGutter`), an
  update-notice target (its body or one of its buttons), a close-confirmation
  modal target, and nothing, which includes one frame on leaving chrome to clear
  its hover.

The hit tests are explicit: tab-strip, background-tray popover, tab context
menu, update-notice, and close-confirmation modal rects recorded by the last egui
pass (so horizontal strip scrolling is included), the scrollbar strip while the
track is visible or dragged, and the painted find-bar rect. egui's own area rects
cannot
tell the grid from chrome, because the scrollbar area spans the window while it
is shown. Motion that requests no frame is coalesced in egui's pending input to
the newest pointer event. Keyboard, wheel, button, focus, and other window events
keep forwarding egui's response. Selection drags, link-hint cursor updates, and
mouse reporting keep their own repaint and report paths.

Synchronized output defers **all** presentation sources, including chrome and
blink, until the end marker or a one-shot 150 ms recovery deadline. Parsing,
replies, and input continue. See [PTY scheduling](pty.md#fair-draining).

## Configuration application and persistence

Sources: [`config.rs`](../../src/config.rs),
[`app/settings.rs`](../../src/app/settings.rs),
[`app/persistence.rs`](../../src/app/persistence.rs).

1. Startup loads defaults, then the selected TOML file. `--config` selects the
   read/save path; `--theme` owns the session theme over the file value.
2. Settings widgets edit the live `Config`. `diff_actions` routes only relevant
   changes: theme/terminal tuning to tabs, font/chrome to the renderer, window
   size to the window, log settings to recording/storage, and `[update]` to the
   update controller only (`ApplyActions::update`). Shell/cwd/TERM
   changes apply to **new** tabs. Unrelated chrome/input edits must not clear
   shaping/advance caches; theme/font/metrics changes invalidate relevant state.
3. GUI edits win over later external file edits; there is no file-watch merge.
   With a CLI `--theme` override, color-theme name edits persist without
   replacing the live session palette (`bold_is_bright` still applies live).
4. `ConfigSaver` debounces edits for 300 ms and is the sole runtime config writer.
   One worker owns at most one in-flight write, one replaceable pending snapshot,
   and one result. Generation checks prevent stale results from overriding newer
   status; sequential writes prevent an older save from landing after a newer one.
5. Saves create parent directories, serialize only the keys that differ from
   `Config::default()` (`prune_defaults`; empty sections are dropped), write a
   sibling temporary file, then rename. Because untouched keys are never
   persisted, changing a default reaches existing users; files written before
   this (full dumps) shrink on their next save. A changed default that older
   full files may have frozen still needs a load migration in
   `Config::sanitized` (e.g. the pre-shell-token `word_regex`). Panel close
   forces dispatch; application shutdown flushes and joins the writer in
   `exiting`. Failures remain visible in settings.

Do not move filesystem writes back into the render path or enqueue a save for
every slider frame. The atomic replacement path is not a claim of crash-durable
`fsync` semantics.

### Settings metadata

Sources: [`settings_meta.rs`](../../src/settings_meta.rs),
[`libs/cometty-macros/`](../../libs/cometty-macros),
[`renderer/settings_ui.rs`](../../src/renderer/settings_ui.rs).

Each `[section]` struct in `config.rs` derives `Settings`, and every field
carries a `#[setting(...)]` attribute: its default, label, hint, group, numeric
`range`, `choice` options (`free` allows custom values), and text rules
(`non_empty`, `trim`, `key`), or `skip` for fields without a row. The
`cometty-macros` proc-macro generates the struct's `Default` and a static
`ROWS` table whose entries reach fields through typed `fn(&mut S) -> &mut T`
accessors, so renaming or retyping a field is a compile error rather than a
silent string-key mismatch. There is no runtime reflection.

Choice options may be inline arrays (`choice = ["a", "b"]`) or constant
paths when the options are shared with other runtime logic.

`Config` derives `SettingsSections`: its field order is the sidebar order, and
the macro generates the `SettingsSection` enum (`ALL`, `title`) plus
`visit_section`/`visit_sections`, which hand each typed section struct to a
`SectionVisitor`. Three consumers share those rows:

- the panel renders rows generically (`ShowSection`); only `Custom` rows
  (theme picker, word regex with its `WORD_REGEX_PRESETS` combo, min/max dims,
  add/remove string list for close exclusions)
  and section footers (theme preview, update status) have bespoke widget code;
- `Config::sanitized` repairs loaded files (`Phase::Load`);
- the panel repairs a just-edited value (`Phase::Edit`). Text trimming and
  invalid word-regex replacement only run on load so typing is never undone,
  and shortcut keys are normalized only on edit.

To add a setting, add the annotated field; the row, default, reset, and repair
follow. A missing or invalid attribute is a compile error with the field's span.

## Session persistence

Sources: [`session.rs`](../../src/session.rs),
[`app/session.rs`](../../src/app/session.rs),
[`app/persistence.rs`](../../src/app/persistence.rs).

The snapshot is `${XDG_STATE_HOME:-$HOME/.local/state}/cometty/session.toml`
(owner-only, versioned TOML), independent of `--config`. It records tab order,
each tab's parked (`background`) flag, each shell's working directory (per pane,
with the split layout, focus, and zoom for a split tab), the active
tab, the save time, and the last windowed logical size and physical position,
never commands. A quit snapshot with `restore = "scrollback"` also names one
dump per tab in the sibling owner-only `scrollback/` directory.

- **Ownership:** startup takes a non-blocking exclusive lock on the sibling
  `session.lock`. Only the holder reads or writes the snapshot; a concurrent
  second instance starts fresh, so it cannot duplicate or clobber the first
  instance's tabs. Without an absolute `XDG_STATE_HOME` or `HOME` (and in tests)
  the session is inert.
- **Format and splits:** version 2. A single-pane tab keeps the version 1 shape
  (`cwd`, `scrollback`, `background`). A split tab adds `panes` (cwd + dump per pane
  in layout order), a preorder `layout` node list (`pane` / `split` with `axis` and
  `ratio`), and `focus`/`zoom` pane indices. Version 1 files load as single-pane
  tabs; other versions start fresh. `sanitized` validates every tree (leaf and node
  counts, finite ratios, at most 16 panes, bounded depth); an invalid layout keeps
  the tab as its first pane. Restore spawns each pane at the tab size, installs the
  tree, then resizes by layout; a pane whose shell fails to spawn is dropped and the
  survivors share equal columns. Dump names are unique per snapshot across panes.
- **Source of each cwd:** the kernel-reported cwd of the *shell* pid, cached by
  `Tab::refresh_title` (falling back to the restored spawn directory before the
  first query). OSC 7 is not used: it is label-truncated and may name a remote
  host.
- **Restore:** with `[session] restore = "scrollback"` or `"tabs"`, the first
  window uses the saved size, and the saved position only if a current monitor
  contains its title bar.
  Shells spawn at the final tab count's grid size with `PtySession`'s cwd
  override. Vanished directories fall back to `[shell] cwd`; at most 64 tabs are
  restored; failed spawns are skipped, and none spawning opens a default tab.
  Unknown versions or unreadable files mean a fresh start. Each restored tab's
  terminal (not its shell) replays its dump, when enabled, and is then fed a bold ANSI-cyan
  `Session restored: <save time>` block (with the opt-out hint when contents were
  replayed), all before the shell's first output is drained.
- **Scrollback dumps:** `Grid::dump_primary` writes history plus the primary
  screen (the saved main screen while the alternate screen is active) as plain
  VT text: clusters, `SGR 0`-based style changes, OSC 8, CRLF per row. Default
  colors are emitted as `SGR 0`, ANSI/indexed colors as ANSI or `38;5`/`48;5`/`58:5`,
  and truecolor as `38;2`/`48;2`/`58:2`, so both default and ANSI 0–15 text follow
  the restoring theme. Trailing blank screen rows and default-blank
  cells are trimmed. The format is independent of compact history storage, and
  replay through `Terminal::feed` re-applies every history cap. Hard-broken rows
  end in CRLF while soft-wrapped rows omit CRLF (flushing trailing spaces for
  `Soft`, omitting the synthetic margin cell for `WidePad` when a wide cell
  follows, and clearing BCE tails on colored continuations), so same-width
  restore preserves wrapped links while a narrower restoring window still wraps
  long rows.
  `Terminal::replay` drops any reply or OSC 52 request the dump provokes (a
  tampered file must not type into the shell), clears `pending_attention` and
  OSC 7501 status records, and closes open strings, styles,
  and links. Replay streams the file through `feed` in 64 KiB chunks (no
  whole-dump buffer, so restore holds no dump-sized allocation). Dumps are
  capped at 64 MiB per tab when written and, by file size, before replay; an
  oversized dump is skipped whole. Names are bare `*.vt` files (anything else
  in the snapshot is ignored). Encoding runs on the UI thread in `exiting`. On
  one Apple M3 Pro, quitting with 10 full tabs (~84 MB of dumps) took 0.63–0.89 s
  ([measured](performance.md#long-session-stress-results-measured)).
- **Dump commit order:** dumps get fresh names, are written first, then the
  snapshot is atomically renamed, then every unreferenced dump is deleted. A
  crash leaves either the old pair or the new one. Removal deletes the snapshot
  before the directory.
- **While running:** tab spawn/close/exit/reorder/park/unpark, active-tab switches, shell cwd changes,
  window moves/resizes, and restore-setting edits mark the snapshot dirty.
  `SessionSaver` writes at most once per second, anchored at the first change, so
  a crash restores recent state. These runtime writes are tabs-only (no dumps),
  so the previous quit's dumps are deleted by the first one after a restore.
- **Exit decision** (in `ApplicationHandler::exiting`): tabs still open (Cmd+Q,
  window close) → write (with dumps under `scrollback`); no tab left after one was spawned (every shell exited or
  was closed) → remove; restore `off` → remove; startup failed before any tab →
  leave the file. Writes and removals share one ordered queue, so a stale
  debounced write cannot resurrect a removed session.

On macOS, Cmd+Q terminates the process right after `exiting`, so `run_app` never
returns. Session finalization, PTY shutdown, and the config flush therefore run
in `exiting`; `main`'s tail repeats PTY shutdown and the config flush
idempotently. Fullscreen state and running programs are not restored.

## Update workers

Sources: [`app/update.rs`](../../src/app/update.rs),
[`update/worker.rs`](../../src/update/worker.rs). The pipelines, state table,
staging layout, and trust model are in [updates](update.md).

`UpdateController` does no I/O on the UI thread; construction reads only paths
and the environment. Check and install jobs run on detached named threads
(`update-check`, `update-install`) started by `update::worker::spawn_job`;
housekeeping is a plain detached `update-housekeeping` thread that reports only
through the log. A drop guard armed inside a job thread sends
`Finished { panicked }` after the work returns or unwinds, and the `JoinHandle` is
dropped. Update jobs are not `Startup::spawn_worker` workers: the PTY supervisor
does not own them, nothing joins them, and the process may exit while one runs.
Every message carries a job ID; messages from an abandoned or superseded job are
dropped, and a `Finished` without a result in a working state becomes a failure.

- **Wake:** a job queues a `WorkerMsg` on the controller's channel, then sends
  `UserEvent::UpdateWorker` through a closure holding the shared
  `Arc<EventLoopProxy>` (never a proxy clone). `on_update_worker` drains the
  channel with `try_recv`, refreshes the settings status, and requests at most
  one redraw per batch, only when the visible notice changed or when
  **Settings → Updates** is open and its status changed.
- **Schedule:** the controller exposes one deadline, folded into `about_to_wait`
  with `app::scheduling::earlier` beside the config and session savers.
  `service_update` spawns a check when it is due and never blocks. The deadline is
  absent while disabled, while a check is in flight, and while an update is staged
  or installing. Otherwise it is one deadline: 5 s after launch, 1 s after
  enabling, or the configured interval after job completion (1 h by default).
  There is no separate polling timer.
- **Housekeeping:** started at the end of `resumed`, after the initial tabs spawn,
  in self-update mode only and regardless of `[update] enabled`.
- **Settings:** an `[update]` edit calls `update_settings_changed`. An interval
  edit leaves the current deadline and any running job alone. Disabling clears
  the deadline and cancels and abandons a check, but not housekeeping or a running
  install job. **Check for updates** emits `UpdateAction::CheckNow`, which starts
  an immediate check (even when automatic checks are off) without mutating
  `Config` or scheduling future automatic checks while disabled.
- **Install and relaunch:** the install job copies the staged bundle next to the
  installed one and swaps them, then ends with `Installed { bundle }`. The UI
  thread records the bundle and calls `event_loop.exit()`. `exiting()` saves the
  session, shuts PTYs down, and flushes config as on any quit; its last step,
  `relaunch_after_update`, releases the session lock and starts
  `open -n <bundle>` without waiting.

## What's new after an upgrade

Sources: [`whatsnew.rs`](../../src/whatsnew.rs) (pure rule, Markdown subset,
marker I/O), [`app/whatsnew.rs`](../../src/app/whatsnew.rs) (window state and
wiring), and [`renderer/whatsnew_ui.rs`](../../src/renderer/whatsnew_ui.rs). It is
independent of the updater: it keys off the running version, not off how the
version arrived, so `install.sh` and manual replacement count too.

- **Source of truth.** `CHANGELOG.md` is compiled in with `include_str!`.
  `scripts/release.py` adds each release's finalized notes as
  `## X.Y.Z - YYYY-MM-DD` in the release commit
  ([development](development.md#releasing)). A unit test fails if the running
  version has no entry or the entries are not unique and newest first.
- **Rule.** At the end of `resumed`, `decide` compares the marker
  (`${XDG_STATE_HOME:-$HOME/.local/state}/cometty/last-version`, same base as the
  session snapshot) with `CARGO_PKG_VERSION`:

  | Marker | Result |
  | --- | --- |
  | Missing, unreadable, over 64 bytes, or not `X.Y.Z` | Record the running version silently |
  | Running version equal to or older than the marker | Nothing |
  | Newer, with entries in (marker, running] | Show them, newest first, at most 10 (`more` adds the GitHub link) |
  | Newer, with no such entries | Record silently |

- **Recording.** Closing the window (button or title-bar `x`) writes the running
  version on a detached `whatsnew-record` thread: atomic temp-and-rename through
  `update::fsops::write_atomic`, and never lower than the stored version. The UI
  thread only reads the marker once at launch. A crash before closing shows the
  window again. Write failures are logged under `cometty::whatsnew`.
- **Window.** `App.whatsnew` is gated like the Logs window: the pointer is
  chrome while it is open, and pane drags, tab hover cards, and the background
  popover are suppressed. An open window keeps the egui pass from being skipped
  (it shares the "notice visible" flag of `should_skip_overlay`) and requests
  repaints only on open and close. **Help → What's New…** shows the running
  version's entry without a marker write, and a menu action while a confirmation
  modal is open is ignored like every other panel.
- **Safety.** Entry bodies are parsed into a closed set of blocks (headings,
  bullets, paragraphs, collapsed `<details>`) and spans (bold, code, links); other
  HTML is dropped. Links are stored in the window state and opened by the app
  through `links::open`'s scheme allowlist, never by egui.
- **Not covered.** Two instances started together after an upgrade both show the
  window (each reads the marker before either closes); a launch where the marker
  directory is unwritable shows it every time.

## Logging without UI feedback loops

The event loop is built before logging/config load so configuration warnings can
enter the in-app ring and later wake an open log panel. Logger installation is
nonfatal. There are two independent record filters:

| Sink | Filter |
| --- | --- |
| stderr | `RUST_LOG`, default `error` |
| In-app ring | `[log] filter`, or `cometty=<level>,warn` when empty |

The global maximum is the more verbose sink. A bare `debug` directive would
record dependency debug noise too, so keep the target-scoped default. Invalid
in-progress directives keep the last valid filter and expose the error in the
panel, rather than logging on every keystroke. Panel level/text controls are
display-only; closing it does not disable recording.

`LogBuffer` bounds entry count and accounted bytes, truncates large messages,
and assigns stable IDs/generations. `LogIndex` caches **IDs**, not owning copies
of every retained entry. It fetches bounded slices under the ring mutex, filters
outside it with a cooperative 2 ms target, drops evicted IDs, and fetches only
visible entries for paint. An unchanged frame reads metadata; explicit Copy
takes a complete filtered snapshot. In-progress filtering requests a short
follow-up repaint, not a permanent timer.

The closed viewer must not lock the ring. `ScrollArea::show_rows` relies on
fixed-height clipped rows; allowing multiline expansion breaks scrolling.
Records coalesce wakes only while the panel is open. Performance counters go
directly to stderr without using the ring; see [performance](performance.md).
