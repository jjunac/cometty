# Interaction and view state

The pure models in [`search.rs`](../../src/search.rs),
[`selection.rs`](../../src/selection.rs), [`links/`](../../src/links), and
[`input.rs`](../../src/input.rs) are separate from app dispatch and egui widgets.
The input facade re-exports keyboard encoding, shortcut recognition, and mouse
encoding from [`input/`](../../src/input/). App-side mouse dispatch lives in
[`app/mouse/`](../../src/app/mouse/): hover/repaint policy, press routing, PTY
reporting, local selection, and wheel handling. Per-tab state belongs to `Tab`; system
clipboard access and window focus are shared app concerns.

## Keyboard and IME ownership

In [`app/keyboard.rs`](../../src/app/keyboard.rs), an open close-confirmation modal
takes precedence over everything else (non-repeat `Enter` confirms, `Escape`
cancels only the modal, all other keys are swallowed and withheld from egui).
Otherwise a captured tab-strip gesture gets Escape first (cancelling only that
gesture), and dispatch is intentionally in this order:

1. Settings and Logs shortcuts, including while settings is open.
2. Settings early return: all remaining keys belong to the panel; Esc closes it.
3. Session-only font zoom shortcuts (`Cmd`/`Ctrl` + `+`/`=`/`-`/`0` and numpad
   equivalents, withheld from egui alongside `egui::Options::zoom_with_keyboard
   = false` so egui chrome never rescales out of sync with cell metrics).
4. Search open/re-focus shortcut, after that settings guard.
5. Escape to dismiss an open tab context menu or background-tray popover
   (withheld from egui).
6. Search Esc, Enter/Shift+Enter, F3/Shift+F3, and `Super+G`/`Super+Shift+G`
   (when owned by `MenuShortcuts`), before the egui-consumed check.
7. egui-consumed keys, then park/peek/copy/paste/tab, primary-screen `OSC 133`
   prompt jumps (`Cmd/Super+Up/Down`, optional `Ctrl+Shift+Up/Down`), secondary
   `Super+K`/`Super+A` and `Super+Shift+A`/`Super+Shift+C` fallbacks, and
   local-scroll shortcuts, then PTY input.

Search open is not a toggle. Pending search focus swallows printable/edit keys
until egui grants focus, preventing the opening keystrokes from reaching the
shell. `TextEdit::return_key(None)` keeps focus during search navigation. Closing
the bar must surrender the field's focus; an invisible focused widget can consume
shell keys. Logs/search otherwise follow egui's consumed flag rather than
swallowing all terminal input just because a panel is visible.

`terminal_owns_keyboard` means settings and close confirmation are closed, no
pending find focus, and no focused egui text edit. Two non-obvious consequences
are required:

- **Tab bypasses egui under terminal ownership.** egui-winit consumes Tab for
  focus navigation even without a text field; sending it there can strand focus
  in chrome and starve later PTY keys. Tab-strip/scrollbar/chevrons use
  non-focusable `Sense::CLICK`/`DRAG`, not focusable `Sense::click()`. Grid presses
  surrender stale egui focus.
- **Dead keys arrive as `Ime::Commit`, not necessarily `KeyboardInput`.** Forward
  commits only under the same ownership rule. After egui platform output, the
  renderer reasserts terminal IME when text focus is released; egui otherwise
  disables it and macOS dead keys can vanish before any event reaches the app.
  Cache that handoff so steady frames do not interrupt an ongoing composition.

`map_key` is the pure encoding seam: application cursor/keypad modes, modifier
sequences, function keys, and platform shortcuts are testable without constructing
winit's privately populated `KeyEvent`. Releases do not produce PTY bytes.

## macOS menu bar

[`app/menu.rs`](../../src/app/menu.rs) owns the platform-independent menu action
table, `[input]`-derived accelerator resolution (`MenuShortcuts`), dynamic
enablement/label snapshot (`MenuState`), and action dispatch; [`menu.rs`](../../src/menu.rs)
is the thin macOS `muda` adapter building **Cometty**, **Shell**, **Edit**,
**View**, **Window** (`set_as_windows_menu_for_nsapp`), and **Help**
(`set_as_help_menu_for_nsapp`).

The Shell menu's pane items (Split Pane Right/Down, Zoom Pane, Equalize Panes)
are `muda::IconMenuItem`s. [`pane_icon.rs`](../../src/pane_icon.rs) is the single
glyph definition: egui paints its rectangles directly in the tab context menu,
and the native menu rasterizes them to alpha-only RGBA. `muda` does not mark
images as templates, so `NativeMenu::install` flags every menu item image as a
template afterwards; AppKit then tints the glyphs for light and dark menus. This
was verified to compile and unit-tested for geometry, but native appearance
needs a manual check on a real display.

- **AppKit shortcut interception vs. egui text fields:** Because `NSMenu`
  accelerators run in `performKeyEquivalent:` before `winit` emits
  `KeyboardInput`, **Edit → Cut / Copy / Paste / Select All** route through
  `App::edit_target` (`edit_target_for`): while an egui text field has focus
  (Find bar, Settings input, Logs filter), they queue `egui::Event::Cut`,
  `Copy`, `Paste`, or `Key::A` (`COMMAND`) into `Renderer::push_egui_event`;
  while the modal Settings dialog is open with no focused input or during the
  one-frame Find focus handoff, they do nothing; otherwise they operate on the
  active terminal (`SelectAll` covers scrollback + visible rows on the primary
  screen, or visible rows only on the alternate screen). Opening Settings
  surrenders any stale egui text focus underneath.
- **Close-action repeat guard:** `MenuEvent::set_event_handler` samples
  `NSApplication::currentEvent` on the main thread, checking
  `NSEventType::KeyDown` before `isARepeat()` (calling `isARepeat` on non-key
  events raises an Objective-C exception). `CloseTab`, `CloseWindow`, and `Quit`
  ignore key repeats, matching `keyboard.rs`. **Shell → Close Tab** and
  **Cometty → Quit Cometty** (`⌘Q`) are custom items (never
  `PredefinedMenuItem::close_window` or `PredefinedMenuItem::quit`), so both
  route through the close-confirmation guard and key-repeat check. External
  `-[NSApplication terminate:]` requests (Dock Quit, `Cmd+Tab → Q`) are
  intercepted by [`platform/terminate.rs`](../../src/platform/terminate.rs).
- **Configurable shortcuts and `muda` 0.19 quirks:** `MenuShortcuts::from_input`
  gives user-configured `[input]` shortcuts priority over secondary menu
  defaults (`⇧⌘W`, `⌘X`, `⌘A`, `⇧⌘A`, `⇧⌘C`, `⌘G`, `⇧⌘G`, `⌘K`, `⌘0`, `⌘↑`,
  `⌘↓`) and never shadows fixed OS
  shortcuts (`⌘H`, `⌘Q`, `⌘M`, `⌘,`, `⇧⌘L`). When `[input]` changes, the menu is
  rebuilt and reinstalled because `muda` 0.19's `set_accelerator(None)` does not
  clear an existing macOS `keyEquivalent`. **Edit → Select/Copy Command Output**
  and **View → Previous/Next Prompt** are enabled only when
  `EditTarget::Terminal` owns focus on the primary screen so `⌘↑`/`⌘↓` stay
  native inside egui text fields. **Window → Show Previous/Next Tab**
  intentionally carry no `muda` accelerators because `muda` 0.19 maps
  `Code::Tab` to `"⇥"` instead of `"\t"`. **View → Zoom In / Zoom Out / Actual
  Size** adjust the session-only font size override (`6..=72` pt, 1 pt step,
  cleared by `Actual Size` or a Settings `[font] size` edit) without modifying
  `config.toml`.
- **Dirty-checked state & theme radio checks:** `NativeMenu::apply_state` diffs
  `MenuState` against the last applied snapshot so idle and streaming frames
  make zero AppKit calls. After a **View → Theme** click, `sync_menu(true)`
  forces checkmark reconciliation to counter `muda`'s automatic `CheckMenuItem`
  toggle when clicking the already-active theme. Theme edits route through
  `apply_settings_changes` + `ConfigSaver` and stay disabled while `--theme`
  owns the session.

Headless unit tests cover shortcut derivation/collision rules, the full
`MenuState` enablement/label matrix, `edit_target_for`, repeat guards, modal
blocking, `SelectAll` (primary vs. alt), `ClearScrollback` (history release,
selection rebasing, search invalidation, alt-screen no-op), theme persistence/CLI
precedence, and updater menu routing. Native `NSMenu` rendering, Help search,
Window tiling, and real `performKeyEquivalent:` / `isARepeat` dispatch require a
manual macOS GUI pass; see [manual verification](development.md#manual-verification).

## Close confirmation for running jobs

Sources: [`app/confirm.rs`](../../src/app/confirm.rs),
[`renderer/confirm_ui.rs`](../../src/renderer/confirm_ui.rs), and
[`platform/terminate.rs`](../../src/platform/terminate.rs).

`[window] confirm_close` (`"running"` default, `"always"`, or `"never"`) guards
every user-initiated close or quit: `Cmd+W` / `Ctrl+Shift+W`, strip/popover
`×`, tab context-menu single and bulk closes, `Cmd+Shift+W`, the OS window
close button (`WindowEvent::CloseRequested`), `Cmd+Q` / **Cometty → Quit
Cometty**, and macOS Dock Quit / `Cmd+Tab → Q`. Natural shell exits
(`PtyEvent::Exit`) and confirmed auto-update restarts (`Delivery::Quit`) never
prompt.

- **Live foreground check:** at the moment close/quit is requested (never on
  idle frames or paint), `Pane::live_foreground_job` queries live
  `pty.foreground_pgid()` versus `pty.shell_pid()` plus `procinfo::executable_basename`.
  Silent foreground processes (`sleep`, hung `ssh`, idle editors) are detected
  even without recent PTY output, and root-owned jobs (`sudo`, where
  `proc_pidpath` fails with `EPERM`) still trigger confirmation as `"Running
  process"`. Active `OSC 7501` `working`/`blocked` status on a directly launched
  shell command also counts as running. Closing an idle foreground tab while a
  parked tab is running closes immediately (the parked tab is promoted, not
  killed), while window close and quit inspect parked tabs too and tag them
  `(background)` in the modal.
- **Exclusions:** a shared close-job collector checks `[window]
  confirm_close_exclude` in `"running"` mode only, against the live
  foreground process-group leader's executable basename (case-sensitive).
  Cached display names and unknown names cannot exempt jobs; this does not
  walk descendants or infer names from program status. The modal lists only
  triggering jobs in this mode and warns if other jobs are excluded;
  reconciliation drops vanished panes from both sets. `"always"` still
  confirms even when idle and lists all detected jobs. `"never"` skips
  inspection. Close targets and process shutdown are unchanged.
- **Stable identities & reconciliation:** `ConfirmClose` stores target `Tab::id`s
  rather than vector indices. PTY draining continues while the modal is open;
  if a targeted tab exits naturally, `App::reconcile_confirm_close` removes its
  ID and auto-dismisses the modal if no targeted tab survives, preventing a
  shifted neighbour from being closed. Confirming `CloseWindow` / `Quit` exits
  the event loop with `self.tabs` still populated so `exiting()` saves the
  session snapshot as usual.
- **Modal invariants:** `renderer/confirm_ui.rs` paints a dim backdrop and
  centered themed card in one egui modal layer at `Order::Tooltip` (above
  Settings, Logs, Find bar, Tab bar, Scrollbar, and Update notice). A backdrop
  press neither dismisses the modal nor raises the scrim above the card. The
  card uses non-focusable
  `Sense::CLICK` buttons so terminal keyboard/IME handoff stays clean after
  dismissal. `App::on_keyboard` owns `Enter` (non-repeat confirm) and `Escape`
  (cancel only the modal, preserving Settings underneath if open); all other
  keys, IME commits, pointer presses, and wheel events are blocked from reaching
  underlying chrome or the PTY, while focus loss keeps the modal open.
  `Cmd+Q` / `CloseWindow` escalates a tab-close prompt to a quit/window-close
  prompt, and repeating `Cmd+W` / `Cmd+Q` while open never auto-confirms.
- **macOS AppKit termination hook:** [`platform/terminate.rs`](../../src/platform/terminate.rs)
  installs an ivar-free subclass on winit's `NSApplicationDelegate` implementing
  `applicationShouldTerminate:`. When `confirm_close` is `"never"`, `exiting()`
  has started, or `NSAppleEventManager`'s `kAEQuitReason` indicates macOS
  logout/restart/shutdown (`'logo'`, `'rlgo'`, `'rest'`, `'shut'`), it returns
  `NSTerminateNow`. Otherwise it sends `UserEvent::TerminateRequested` through
  the shared `Arc<EventLoopProxy>` and returns `NSTerminateCancel` so the egui
  modal runs in normal `NSDefaultRunLoopMode` (unhiding/activating/focusing the
  window if confirmation is required, or calling `event_loop.exit()` immediately
  when no jobs are running).

Headless unit tests cover the mode matrix, all close/quit paths, parked-tab
visibility, session-preserving exit, escalation, repeat guards, natural-exit
reconciliation, keyboard/IME/mouse/menu blocking, live Unix PTY silent-job
detection, egui modal layout/clicks/focus, and windowless Objective-C delegate
subclass installation. Real macOS Dock Quit, `Cmd+Tab → Q`, unhide from `Cmd+H`
or minimized state, and visual checks across themes require a manual macOS GUI
pass.

## Search: separate matches, projection, and navigation

[`app/search.rs`](../../src/app/search.rs) owns `SearchPanel`; the renderer paints a
[`SearchView`](../../src/search.rs), not the full result list.

- A query with any uppercase scalar is case-sensitive. Otherwise query and row
  text use the same per-character lowercase mapping; ASCII gets a cheaper path.
- Match non-overlapping text within each visual row. Lead text maps bytes back
  to columns; an intersected wide cluster highlights both columns. Trailing
  blank tails are excluded. Alternate-screen search examines that screen only.
- Matches cache against `grid.content_version`. Query/open changes pick an
  initial match and may reveal it; background content refresh **must not scroll**.
- Streaming output throttles full rescans to 150 ms. A separate trailing-refresh
  deadline ensures the final rescan happens even when no cursor blink is due.
  This remains a synchronous full-history scan, **not incremental matching**.
- Visible projection binary-slices the sorted matches. Its per-tab key includes
  match generation, current match, viewport base, rows, and columns. An `Arc`
  shares the cached view with rendering without a deep per-frame clone.
- Search captures `(row ID, revision, width/sub-row key)` plus
  `history_dropped`. While a rescan is throttled, projected highlights/reveal
  must not target unrelated recycled rows or stale pre-resize columns; line
  indices rebase over eviction.
- Navigation wraps and reveals with minimal scroll. Closing drops identities
  and projection, and releases result capacities larger than **1 MiB**; small
  vectors may be reused. Inactive tabs can still retain an open search.

Every match is still stored, and rescanning constructs a replacement before
dropping old results. Visible-only highlighting is not a search-memory bound.
See [memory](memory.md#remaining-limits-and-follow-up-work).

The painted find-bar rect is used for pointer/wheel hit testing, preventing
chrome interaction from starting terminal selection. Navigation chevrons are
painted shapes because bundled egui fonts do not supply the desired arrow glyphs.
Tab switches invalidate search state as needed; equal tab-local versions do not
prove equal terminal contents.

## Selection and mouse routing

Visible per-pane egui scrollbars own only their track rectangles, even while
kept visible by a nonzero scrollback offset. The overlay uses a single
`egui::Context::run_ui` pass so widget plugin hooks run (including selectable
label drag cleanup) without repeating one-shot overlay actions. Settings and
close confirmation block new terminal presses independently of egui's
consumption hint; releases still finish a previously started gesture.

Selections use global row/column coordinates, projected to the viewport for
paint. `history_dropped` rebases both endpoints and drag anchor; cancel when an
endpoint was evicted instead of selecting recycled storage. Resize/alternate
buffer transitions clear selection. Output outside a drag clears that tab's
selection; background output must not clear the active tab's selection.

Double-click word selection uses the configured match-words regex, triple-click
selects a line, quadruple-click selects the enclosing `OSC 133` command output
block on the primary screen (falling back cleanly to a fresh single click when
no marked command covers the row), and wide continuations resolve to their lead.
Left-clicking a marked prompt row in the 6-point left exit-status gutter also
selects that command's output (preceding mouse reporting, never starting a cell
drag). Compilation and validation share a one-pattern-per-thread cache,
including invalid edits and default fallback. This is bounded by entries, not
arbitrary user pattern length. Copy trims row tails and skips continuation
placeholders; direct single-command output copy uses `selection::extract_range`
so even 1-cell outputs copy cleanly, and existing helpers must use the same
projected history semantics.

Application mouse modes coexist with local operations: Shift forces local
selection/scrolling, link activation precedes mouse reporting, and the matching
release after a link-open press is swallowed. SGR (`1006`) releases carry the
released button (`0`/`1`/`2`) with suffix `m`, while legacy X10 uses `Cb=3`.
Motion reports deduplicate encoded cell/button/modifier state, seeded on press
and release so subpixel jitter within one cell does not emit a spurious drag or
hover; preserve transitions. Releases reach the PTY only for presses reported on
the active tab, still completing (clamped to the grid or last reported cell) if
Shift is pressed later or the pointer leaves the grid.

## Hyperlinks and clipboard security

OSC 8 runs take priority over plain-text URL and path detection. Web detection
recognizes allowlisted schemes (`http`, `https`, `ftp`, `mailto`) and `www.`,
with boundaries/trailing punctuation handling and byte-to-column spans. `www.`
opens as `https://`. When `[links] open_files` is enabled (the default), local
`file://` URLs (OSC 8 and plain-text) and, when `[links] detect_paths` is also
enabled, plain-text local paths (`/…`, `~/…`, `./…`, `../…`, relative paths
containing `/` or an alphabetic extension, quoted paths, `--flag=path`,
`git diff` `a/`/`b/` prefixes, and `:line[:col]` / `(line,col)` suffixes) are
also detected. Plain-text URLs and unquoted paths stop at Unicode box-drawing
and block-element borders (`U+2500..=U+259F`).

Multi-line plain-text links are joined by a shared grid-aware engine used by
both `HintView::build_with_probe` and `links::detected_link_at_in_grid`
(`App::link_under_cursor`), keeping underlines, pointer-cursor feedback, and
click targets identical:

- **Soft-wrapped rows:** `RowWrap` (`None` / `Soft` / `WidePad`) joins
  consecutive auto-wrapped rows across live storage, scrollback, and viewport
  edges (bounded by `MAX_LINK_WRAP_ROWS` = 128 and `MAX_URI_CHARS` = 4,096
  bytes, and isolated from
  main scrollback while on the alternate screen). `RowWrap::WidePad` skips the
  synthetic margin padding cell inserted before a wrapped double-width cluster.
- **TUI / pane continuations:** when `RowWrap::None` (e.g., `tmux`, `opencode`,
  `vim`, or `less` redrawing via `CUP`), adjacent rows sharing matched vertical
  borders, right-edge scrollbar glyphs, or background-color card/sidebar edges
  (and on the alternate screen, full-width or symmetric-margin columns) chain
  when the trailing token reaches the pane's right edge, aligns with the pane's
  left margin or token start on the next row, and passes anti-false-positive
  guards (no OSC 8 crossing, no unbalanced closing bracket at the margin, and
  no merging into a new standalone URL scheme without a URL connector).
  Speculative multi-row joins only keep and claim links that span at least two
  rows, so failed path joins still fall back to single-row detection. On the
  primary screen without pane borders or card boundaries, `RowWrap::None` is
  authoritative so exact-width hard-broken lines never join.

Link hints cache per tab by `(grid view version, detect_urls, open_files,
detect_paths, local_cwd, link_hint_generation)`; modifier presses bump
`link_hint_generation` once (picking up newly created/deleted files) while
pointer motion over the grid stays a cache hit with zero `stat()` calls and no
repaints. Modifier changes still repaint and update cursor feedback with
unchanged text. Plain-text paths and `file://` links are only underlined and
clickable when their resolved local target exists (regular file or directory);
existence probes inside one `HintView` build are deduplicated and capped at
**256 unique probes** (`MAX_PATH_PROBES`).

`Terminal` retains a bounded `OSC 7` authority host (at most 255 bytes; longer
authorities classify as `CwdHost::Oversized` without copying). `Tab::local_cwd`
uses a live local-host `OSC 7` directory while a local job owns the TTY,
suppresses local resolution (`None`) while a live remote-host `OSC 7` (such as
integrated `ssh`) is active, and otherwise uses `shell_cwd`.

The web-only API (`links::sanitize_uri` / `links::open_command` / `links::open`,
also used by the updater) remains strictly limited to `http`, `https`, `ftp`,
and `mailto` with controls stripped. Terminal clicks route through
`LinkTarget` (`Url` vs `File`) and `links::open_target`:

- Local `file://` URIs must have an empty host, `localhost`, or a match for the
  local hostname (remote hosts are refused), reject NUL/control bytes before and
  after percent-decoding, and reject Windows UNC paths.
- At open time, `fs::metadata` and `fs::canonicalize` inspect both the clicked
  path and any symlink target; special files (FIFOs, sockets, devices) are
  refused. Dangerous bundles/launchers/installers (`.app`, `.command`, `.pkg`,
  `.dmg`, `.desktop`, `.exe`, etc.) always reveal in the file manager
  (`open -R` on macOS, parent dir via `xdg-open` on Linux, `explorer.exe
  /select,…` on Windows) rather than launching. Under the OS default opener,
  executable regular files (`+x` on Unix) also reveal instead of executing.
- Optional `[links] file_opener` templates split into argv via
  `pty::split_command_args` (no shell interpolation) *before* substituting
  `{path}`, `{line}`, and `{col}` within each argument token (`argv[0]` is never
  substituted; `{path}` is replaced last so filenames cannot inject arguments or
  re-expand placeholders). On macOS, bare program names missing from launchd's
  minimal `PATH` fall back to `/opt/homebrew/bin`, `/usr/local/bin`, and
  `$HOME/.local/bin`.
- macOS/Linux default openers use direct argv (`open`/`xdg-open`), not shell
  interpolation. Windows' `cmd /C start` rejects cmd metacharacters even inside
  a quoted URI or path.

OSC 52 parsing emits requests, not clipboard API calls. The app applies
`off` / `write` / `read-write`, with reads opt-in because they can exfiltrate
clipboard contents. Decode and final-text caps are separate from the raw OSC
bound. Handle operations before tab-index removal so replies stay with the
requesting tab. Log sizes/policy decisions, never clipboard payload contents.

## Split panes

Sources: [`panes.rs`](../../src/panes.rs) (pure tree and geometry),
[`app/panes.rs`](../../src/app/panes.rs) (commands, hit-testing, drag),
[`input.rs`](../../src/input.rs) (`pane_shortcut`).

A tab owns a binary split tree of pane IDs plus its `Pane` payloads. Pane IDs
share the tab-ID counter, so they are session-unique, and a tab's first pane
takes the tab's ID. `Tab` dereferences to a pane, so code written for "the
active terminal" acts on the **focused pane**; code that needs every pane
iterates `Tab::panes` explicitly.

- **Shortcuts** resolve in `keyboard.rs` after the find bar and before copy/paste,
  and never reach the PTY. Splits, zoom, and equalize ignore key repeat; focus and
  resize repeat. `Cmd`+Alt+letter is never used (macOS composes it).
- **Focus:** a press on a pane focuses it first and then acts there (selection,
  link open, mouse report), so a click is never delivered to a pane that is about
  to lose it. Chrome presses (tab bar, find bar, popover, tab menu, update notice,
  open panels or modal) never move focus. Directional focus picks the nearest
  rectangle by edge distance, then overlap; moving focus leaves zoom.
- **Pointer target:** the wheel acts on the pane under the pointer without moving
  focus. It sets `Tab::input_target` for the duration of the handler
  (`App::with_pointer_target`), which `Deref` follows and which is always
  cleared. Hover-only features (link underlines, prompt-gutter tooltip, mouse
  motion reports) follow the focused pane.
- **Cells:** `Renderer::cell_in_pane`/`cell_in_pane_clamped` map pixels to the
  target pane's grid, using its rectangle and gutter; there is no window-global
  grid mapping any more.
- **Dividers:** `ChromeHover::Divider(axis)` gives the resize cursor and, like
  other hover targets, repaints on entering, leaving, or switching orientation. A
  left press on a divider (2 logical points of slop) starts a `PaneDrag` that owns
  the pointer until release; ratios change per move and terminals/PTYs resize once
  per frame (`pane_layout_dirty`, applied before output is fed). A pane closing
  mid-drag ends it. Key resizes, equalize, and zoom call the same
  `after_layout_change`.
- **Close:** `Cmd+W` closes the focused pane, then the tab on the last pane. A
  shell exit removes only its pane (`Tab::remove_pane`), the sibling inheriting
  the space; the tab closes with its last pane.
- **Confirmation:** `PendingClose::Pane` guards a pane close; tab, bulk, window,
  and quit closes list a running job per pane (`RunningJob::pane_id`). A pane that
  disappears drops its job (and a `Pane` confirmation) from an open dialog.
- **Search, selection, scrollbar, link cache:** per pane. Only the focused pane
  draws the find bar and its highlights.
- **Attention:** each pane has its own marker (`Pane::pane_attention`, a border
  tint) set when it flags something and is not the focused pane of a tab the user
  is looking at. The tab's glow (`Tab::attention`) still follows `App::tab_seen`;
  seeing a tab clears its glow, acknowledges every pane's OSC 7501 results, and
  clears only the focused pane's marker. Focusing a pane clears its marker. Tab
  badges sum OSC 7501 counts and "running" over all panes; the title, `$cwd`, and
  hover card come from the focused pane.

Zoom shows only the focused pane at the full area. Hidden panes keep draining and
keep their last grid size, so zooming never signals their children; navigation,
a split, closing the zoomed pane, or the toggle ends it. Equalize also leaves zoom.

## Tab ordering and pointer ownership

Tab bodies support primary-button drag-to-reorder within the existing window.
The app owns the toolkit-free [`TabDrag`](../../src/tabbar.rs) gesture; native
press/motion/release events advance it even between painted frames. A horizontal
move of **6 logical points** starts the drag and activates its source. A click
below that threshold keeps the normal tab-switch behavior. Close `×`, park `↓`,
`+`, and empty titlebar chrome capture their release but never become reorder
sources; empty chrome retains macOS native window drag/zoom handling.

The default 38-point side margins (`tabbar.inset_x`) leave empty chrome before
the tabs (after the macOS traffic-light reserve) and after `+` for window dragging.
Painting and window-drag hit testing share the same inset geometry.

On macOS, transparency and a full-size content view alone do **not** disable
AppKit's implicit titlebar window drag: it can steal a tab's press before winit
dispatches it. [`platform/titlebar.rs`](../../src/platform/titlebar.rs) installs an
ivar-free subclass on this window's content view before renderer/IME setup. Its
`_opaqueRectForWindowMoveWhenInTitlebar` override returns the current view bounds,
marking the titlebar content as app-owned. This is an isolated, undocumented
AppKit hook: recheck it when upgrading winit or supported macOS. It does not
modify the global winit view class, replace event/GPU/IME methods, or turn off
`NSWindow.isMovable` (which would also affect system tiling/display management).
The app's explicit window-drag/zoom path accepts only empty chrome; painted
tab/close/park/plus hit rects take precedence over geometric fallback, and a
latched tab press cannot fall through to a native window move before its threshold.

[`renderer/tabbar_ui/`](../../src/renderer/tabbar_ui) owns the widgets, clipped
hit rectangles, horizontal scroll position, and title-width cache. Tab, close,
and park-widget IDs use the stable `Tab::id`, not an index or title. The grabbed
tab follows the pointer horizontally and paints above neighbours, which shift to
preview its destination. This is only a projection: the model order changes once
on a valid release inside the tab-row viewport, excluding traffic lights and
`+`. The destination uses the grabbed fraction of the tab width and the current
scrolled layout, so a partially visible tab or a resized strip keeps its source.

Escape, focus loss, a vanished source, dropping outside the viewport, or having
fewer than two foreground tabs cancels the reorder, not the terminal's
selection/search.
Cancellation suppresses a trailing click and retains the matching release guard.
Focus loss releases motion capture immediately so an outside button release
cannot leave the window stuck. A new primary press retires that guard. During
capture, motion, additional presses, wheel input and the primary release never
reach terminal selection or mouse reporting; Escape precedes panel/search/PTY
handling and is withheld from egui too. Strip controls remain non-focusable.

Overflow still scrolls with the wheel/trackpad. A held drag in the viewport's
24-point edge bands scrolls at up to 600 points/second; only a changing offset
requests another frame. Release/cancellation, leaving the edge, or reaching the
scroll limit stops that source of wakeups. Pending strip presses also repaint on
motion before egui has processed the press, so threshold crossing cannot be
stranded by hover-motion coalescing.

The returned drop action carries a stable source ID. [`app/tab/`](../../src/app/tab)
moves the entire existing `Tab`, remaps the active index and PTY round-robin cursor,
and marks the session dirty. It does not respawn/resize terminals, invalidate
search or shaping caches, reset the shared drain allowance, or change the active
terminal identity. `$tab` labels and direct-tab shortcuts follow the committed
order; the session snapshot and quit-time dumps use that order too. Headless
gesture/widget/state tests cover these decisions, not native drag feel or latency.
The macOS-only windowless Objective-C test checks subclass installation, ABI,
inherited state and per-view isolation, not Window Server drag arbitration.

### Tab context menu

Right-clicking any foreground tab cell (`StripTarget::Tab`, `Close`, or `Park`
via `StripTarget::tab_id`, including on a lone tab) while Settings is closed and
no tab drag holds the pointer opens a themed egui popup (`TabContextMenu`,
`Order::Tooltip`) at the clamped cursor position. Actions carry the target tab's
stable `Tab::id`:

- **Duplicate Tab:** spawns a new foreground tab immediately to the right
  (`index + 1`) in `local_cwd().or_else(|| shell_cwd())` when that directory
  exists, updating `DrainSchedule::inserted`.
- **Split Right / Split Down:** `App::split_tab_by_id` splits that tab's
  *focused* pane through the same `plan_split` path as the shortcut, without
  switching tabs; each row is disabled when a dry-run `plan_split`
  (`App::can_split_tab`) finds no room (pane cap or minimum size). Rows carry
  `PaneIcon` glyphs painted in a fixed left gutter that every label reserves.
- **Send to Background:** shares `App::park_tab_for_window(id)` and displays the
  configured shortcut hint when the clicked tab is active.
- **Move Left / Move Right:** shares `App::reorder_tab` within the foreground
  prefix (`disabled` at strip edges).
- **Copy Path:** copies `Tab::current_cwd()` (full unshortened path following
  `$cwd` precedence, falling back to `spawn_cwd`; disabled when unknown).
- **Close Tab / Close Other Tabs / Close Tabs to the Right:** bulk closes target
  the foreground prefix only (parked background tabs are preserved). Surviving
  active tabs (including a background peek) stay displayed; when the active tab
  is closed by a bulk action, focus lands on the clicked tab.

Every row and separator uses non-focusable `Sense::CLICK`, so the terminal keeps
keyboard/IME ownership and clicks on disabled rows or overlapping strip controls
never leak underneath. `over_tab_menu` precedes `over_tab_bar`, `tab_drag`,
titlebar drag, `over_search_bar`, `over_scrollbar`, and link-cursor checks;
motion over the menu maps to `ChromeHover::TabMenu` and does not emit PTY hover
reports. Escape (withheld from egui before search/PTY), focus loss, wheel
outside the menu, panel/popover/tab mutations, a vanishing/parked target, or a
hidden bar (`bar_height_points <= 0`) dismisses the menu. Outside clicks on the
terminal grid or empty titlebar chrome dismiss and swallow the press; left-clicks
on interactive chrome act in one click, and right-clicking another foreground
tab moves the menu there. Headless tests cover clamping, enabled/disabled
actions, secondary-button non-activation, overlap click absorption, grid-press
swallowing, and zero focus/idle repaints.

### Tab hover tooltip

Hovering a foreground tab body (`StripTarget::Tab(id)`) or a parked row body
inside the background-tab popover (`TabbarUi::popover_row_at`, excluding its
`↑` and `×` buttons) shows a non-interactable, non-focusable `Order::Tooltip`
card (`TabHoverCardView`) when `[tabbar] hover_tooltip` is enabled (the
default):

- **Contents:** the full untruncated tab title (`App::full_title_for_tab`,
  sharing the exact `live_title`/`title_format` logic with `title_for_tab`), a
  painted running/idle/attention dot plus the foreground process's full command
  line (`procinfo::command_line` via `KERN_PROCARGS2` on macOS or
  `/proc/<pid>/cmdline` on Linux, falling back to `procinfo::command` / cached
  basename), and summed per-core CPU % and decimal SI RAM (`KB`/`MB`/`GB`,
  macOS `ri_phys_footprint` / Linux RSS) across the tab's live process tree
  (`procinfo::process_tree_stats`, capped at `MAX_TREE_PIDS` = 256).
- **Anchoring:** foreground tabs anchor horizontally centered below the hovered
  tab's visible rect (`tabbar::hover_card_pos`, clamped to window margins);
  background-popover rows anchor to the left of the popover aligned with the row
  (`tabbar::popover_hover_card_pos`), falling back below the popover on narrow
  windows.
- **Off-paint timing (`app/tab_hover.rs`):** all process syscalls and deadlines
  stay in `App::tab_hover`, never on paint. Entering a tab takes baseline
  sample #1 immediately and schedules a single **400 ms** delay; when due,
  sample #2 computes an accurate CPU % before the card paints for the first
  time. Leaving a visible card enters a timer-free **300 ms** glide grace window
  so sweeping across `×`/`↓` into an adjacent tab switches immediately (warming
  up CPU for **250 ms**). While visible, metrics refresh every **1 s** and skip
  redraws whenever the formatted card snapshot is unchanged.
- **Dismissal & suppression:** any mouse press, keyboard/IME input, focus loss,
  visual suspension, tab drag, strip/popover wheel scroll, opening panels/menus,
  or tab mutations dismiss the card; clicks and typing suppress re-triggering on
  that same tab until the pointer moves off it. Headless tests cover parsers,
  live self/child introspection, anchor clamping, state transitions, click-through,
  and zero focus/idle timers; native hover feel requires a manual GUI pass.

## Background tabs and in-place peek

Parked tabs stay in the same `App::tabs` vector (PTY scheduling, resize,
snapshot, search, and session all remain uniform) but occupy a prefix/suffix
split: foreground tabs fill `0..foreground_count`, parked tabs follow. That
keeps strip indices, `Cmd+1..9`, `Ctrl+Tab`, reorder, and foreground `$tab`
labels index-aligned; only the strip's label projection filters the suffix out
(a parked tab keeps its combined position for a unique `$tab`).

- **Park/unpark** moves the whole tab and never respawns or resizes it.
  Parking the only foreground tab first spawns a replacement prompt in the
  tab's `shell_cwd`, so a window always keeps one foreground tab; if that
  replacement cannot spawn, the original tab stays foreground.
- **Strip button:** hovering a foreground tab reveals a painted `↓` with
  “Send to background” help. Its fixed **14-point** (`TAB_PARK_RESERVE`)
  left-hand hit box immediately follows `×` (whose own hit box is `4 + close_reserve`,
  24 points by default); a lone foreground tab, which has no close button, puts
  `↓` in its leftmost slot. Multi-tab titles reserve both controls' space (a
  lone foreground tab reserves only `↓`) and stay centered
  in the remaining title region, so hovering never reflows them. Shortcut hints
  stay on the right even during hover; when both left controls leave less title
  width than the measured ellipsis, the hint is omitted to keep the label visible.
  The button is present whenever the strip is visible.
  Its stable-ID action and the keyboard shortcut share
  `App::park_tab_for_window`; clicking an inactive tab's button preserves the
  displayed terminal, including a background peek. The button uses non-focusable
  `Sense::CLICK`, is `StripTarget::Park`, and never starts a tab/window drag.
- **Peek** sets `App::active` to the parked tab without moving it. The strip
  paints `active: None` (no inner pill) and the tray badge is highlighted;
  keyboard/IME, search, selection, and mouse reporting then act on the peeked
  tab. Leaving a peek returns to `last_foreground_tab`; `Ctrl+Tab` and
  `Cmd+1..9` always target the foreground prefix and therefore exit the peek.
  Clicking any foreground tab exits the peek without unparking its background
  tab. `App::can_drag_tab` is shared by native press admission and gesture
  reconciliation: a lone foreground tab captures the chrome release with no
  reorder source, so its click is not suppressed just because parked tabs exist.
- **Closing** the last foreground tab promotes a parked tab instead of
  quitting; closing the peeked tab returns to the foreground tab.
- **State dot:** `Tab::refresh_title` derives running/idle from `OSC 133`
  prompt lifecycle combined with `tcgetpgrp` versus the shell pid (no timer):
  `Executing` is always running (covering builtins, loops, and integrated remote
  `ssh` commands), `Prompt` is always idle (ignoring async prompt workers),
  `Input`/`AfterCommand` are idle once `C`/`D` lifecycle has been observed (or
  fall back to `tcgetpgrp` for partial `A`/`B`-only prompts), and `Unknown`
  falls back completely to `tcgetpgrp`. A running→idle transition—or an
  `OSC 133` command completion inside a single drain burst—on a parked tab that
  is not displayed sets `bg_attention`, cleared on peek or unpark. A `blocked`
  OSC 7501 record also counts as attention and a `working` one as running. The
  badge prefers the attention color over the running color. Ordinary `OSC 133`
  command completions do not trigger foreground tab glow.
- **Geometry:** `background_tray_width`/`tray_rect` reserve one `plus_gap` plus
  a pill to the right of `+`; the tab container loses exactly that width.
  Painted tray rects are `StripTarget::BackgroundTray`, so they beat the macOS
  empty-chrome window drag, like tabs/close/park/plus.
- **Popover:** an egui area anchored right-top under the tray, painted only
  while open. Rows, the painted unpark arrow, and `×` use non-focusable
  `Sense::CLICK`, so the terminal keeps keyboard/IME ownership. The painted
  rect is recorded for `ChromeHover::Popover` (pointer repaint),
  `press_on_chrome`, and wheel consumption. Escape, an outside press, tab
  switch, focus loss, or an empty parked list closes it; a press on the badge
  toggles it once (the outside-press close excludes the badge itself).
- **Session:** `TabState.background` restores the parked list. Restore
  partitions foreground tabs first, maps the saved active tab by identity
  (failed spawns do not shift it), and promotes the active tab if a hand-edited
  snapshot parks everything.

Headless widget/state tests cover park-button hit geometry, stable-ID actions,
title/hint hover layout, non-focusable controls, tooltip settling, foreground-only
drag admission, peek-to-foreground click/input routing, and replacement-unavailable
no-ops. They do not verify native titlebar interaction or a successful window-backed
replacement spawn; see [manual verification](development.md#manual-verification).

## Program status badges and attention

Tabs project their terminal's [OSC 7501 records](terminal.md#program-status-osc-7501)
into `TabLabel::status` / `BackgroundTabLabel::status` (a `StatusSummary`).
The widget paints one icon-and-count item per non-empty state, ordered
blocked (`!` in a ring, palette 3), working (circling arrows, 2), error (`✕`,
1), done (`✓`, 4), idle (hollow ring, border color). Icons are stroked egui
shapes, not font glyphs (the bundled fonts lack reliable symbols), and static:
a working badge schedules no frames. `tabbar::fit_badges` drops trailing items
so the title keeps at least `BADGE_MIN_TITLE` points.
`tabbar::title_badge_layout` centres the fitted title and its badge as one
group in the strip's title region, so the badge sits right after the text
(with no badge the title is centred as before); popover rows put it right
after the left-aligned title. Record changes are chrome changes in the drain
(`status().version()`).

Attention signals (BEL, OSC 9/777 notifications, OSC 7501 transitions into
blocked/done/error) are coalesced per drain per tab, then routed by
`App::tab_wants_attention`:

- `tab_is_seen` is `index == active && focused`. A seen tab never glows; its
  `done`/`error` results are acknowledged on the spot, as are records
  re-reported while it is watched.
- An unseen tab (another strip tab, a parked tab, or any tab while the window
  is unfocused) gets `Tab::attention = Some(now)`, the pulse start. A tab that
  is already glowing restarts its pulse only after `GLOW_REPULSE` (10 s), so a
  periodic bell cannot keep frames running. `[tabbar] attention = "off"` never
  sets it.
- `App::tab_seen` clears the glow and acknowledges `done`/`error`. It runs on
  `switch_tab` (activation and peek), `park_tab` (for the revealed neighbour
  when parking the focused active tab), `unpark_tab`, `on_focused(true)` for the
  displayed tab, and after removals reconcile a new focused active tab.

Painting: `tabbar::glow(started, now, mode)` returns the intensity and the next
frame delay. `pulse` breathes twice over `GLOW_PULSE` (1.5 s) from and back to
`GLOW_STEADY`, requesting at most 16 ms frames through
`ctx.request_repaint_after`, then returns `Duration::MAX`; `static` is steady
from the start. A strip tab gets an accent outline plus a soft halo on its
pill, a parked tab lights the tray badge outline plus a soft halo (colored from
the highest-intensity glowing parked tab) and a 3-point bar on its
popover row. Red marks a tab with an `error` record, blue otherwise. While
visuals are suspended no frame runs; the pulse follows wall-clock time, so an
uncovered window shows the settled glow. On platforms that hide the strip for
a single tab, a lone tab has nowhere to glow.

Headless tests cover the seen/unseen matrix, clearing paths, burst coalescing,
the drain route, badge fitting, and that a settled or static glow requests no
repaint. They do not measure GPU or idle cost; see [idle](idle.md).

## Tab-label source policy

[`app/tab/`](../../src/app/tab) formats `$title`, `$command`, `$cwd`, and `$tab`
with braced variables, literal `$$`, and single-pass substitution. Missing values
expand empty; never strip literal separators to make a partial label look nicer.
An empty render or no filled referenced variable falls back to `Tab N`.

- `$command` is the foreground **process-group leader**, not an arbitrary child.
  Pipelines therefore report their first command; a prompt reports its shell.
- `$cwd` uses the **shell's** kernel cwd, not a walking foreground job's cwd.
  At the local prompt (`pgid == shell_pid`), the kernel value beats stale OSC 7.
  While a job owns the TTY (including an integrated remote `ssh` shell emitting
  both `OSC 7` and `OSC 133`), a live OSC 7 from that job/remote shell wins and
  remote `OSC 7` still suppresses `local_cwd`, else shell cwd.
- `osc7_is_live` compares report generation with the last prompt baseline;
  a finished job's leftover path must not resurface during the next job.
- **Live title** (`[tabbar] live_title`, default on): while a job owns the
  TTY (`Tab::running`) and set a non-empty OSC 0/1/2 title since the shell last
  owned it (`title_is_live` against `Foreground::title_baseline`), the
  trimmed title, truncated to `max_label_chars`, replaces the whole template.
  At the prompt the template always applies, so shells that title every prompt
  keep it; a title a finished job left behind never resurfaces. Unknown
  foreground groups are never jobs, so a title cannot stick there either.
- Refresh kernel facts only after output, once per touched tab/burst. Cache
  command lookup until pgid changes, keep facts on failed queries, and keep all
  process syscalls off paint. Do not query immediately at spawn: before exec,
  the child can still look like cometty itself.

[`procinfo.rs`](../../src/procinfo.rs) uses macOS process APIs or Linux `/proc`, with
best-effort empty/OSC fallbacks elsewhere. The OS window title follows the active
OSC title or configured app name, separately from the tab-label template. The
tab strip is always present on macOS to reserve traffic-light/titlebar space;
elsewhere it hides for a single tab.
