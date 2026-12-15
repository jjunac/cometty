# Terminal model

Sources: [`term.rs`](../../src/term.rs), [`term/control.rs`](../../src/term/control.rs),
[`term/osc.rs`](../../src/term/osc.rs), [`term/parser.rs`](../../src/term/parser.rs),
and [`grid/`](../../src/grid). `term.rs` owns terminal state and its application
API; control interpretation and OSC handling live in their respective modules,
with focused tests alongside them.

## Parser ownership and interpretation

`Terminal` owns a `BoundedParser`, a `Grid`, pending-wrap state, title/cwd facts,
and queues of response bytes/clipboard requests. It implements `vte::Perform`;
the app drains those queues after feeding output. Keep `feed`'s `mem::replace`
parser swap: advancing the parser needs mutable access to the performer without
losing parser state between chunks.

The implemented protocol includes cursor motion/save/restore, erase and
character/line edits, scroll margins, origin/insert/auto-wrap modes, alternate
screens, application cursor/keypad modes, cursor shape/blink, mouse/focus
reporting, synchronized output, SGR attributes/indexed/truecolor, and device/status
queries. `DECRQM` reports supported modes and unknowns; it is not a complete
xterm implementation. The bell (BEL in `execute`, never an OSC's BEL
terminator) makes no sound; it raises the attention flag drained by
`take_attention`. Unhandled controls do not become terminal text. Keep exact
supported sequences and reply behavior in parser tests.

OSC metadata is borrowed and routed once, rather than rejoining a payload for
every handler:

| OSC | Effect |
| --- | --- |
| 0 / 1 / 2 | Cleaned, character-limited title; bumps `title_version` |
| 7 | Bounded percent-decoded `file://host/path` cwd label (capped at `max_title_chars`; authority host capped at 255 bytes, longer or control-containing hosts classify as `CwdHost::Oversized`); never opens a local file |
| 8 | Start/end an interned hyperlink; cells carry an ID |
| 9 | iTerm2 notification raises attention; empty payloads and payloads whose first `;`-delimited field is ASCII digits (such as ConEmu `9;4` progress, `9;9` cwd, …) are ignored |
| 52 | Decode a bounded clipboard request; the app applies access policy |
| 133 | Semantic prompt marks (`A`/`B`/`C`/`D`) on the primary screen (below) |
| 777 | `notify` raises attention; other subcommands are ignored |
| 7501 | Program Status record, or the fixed reply to `7501;?` (below) |
| Other | Bounded debug summary marked unhandled; no application effect |

Summaries escape controls and preview only a bounded prefix. OSC 52 contents are
redacted. Title/cwd limits, URI sizes, and clipboard encoded/decoded lengths are
checked while streaming or **before** large copies; limiting only the final
stored value is insufficient.

## Program status (OSC 7501)

[`progstatus.rs`](../../src/progstatus.rs) implements revision 0.4 of the
[Program Status Protocol](https://control-codes.page/proposals/osc-7501/).
`parse` validates a whole report before `ProgramStatus::apply` touches a
record: payloads over 4087 bytes (4096 with framing) are dropped by length
before any copy; keys are lowercase ≤16 bytes and values use the protocol's
alphabet, otherwise that pair is skipped; unknown keys are ignored and the last
duplicate wins. A missing or unknown `state`, an `id` outside 8 segments of
1–32 `[A-Za-z0-9_.+-]` bytes (128 total), or a `title`/`msg` that breaks its
encoded/decoded cap (256/192, 2732/2048), is not base64 (padding optional),
is not UTF-8, or decodes to any control character discards the report.

- **Records** are terminal-owned (alternate-screen switches keep them), at most
  256 with least-recently-updated eviction. Only the id and state are kept:
  `title` and `msg` are validated against their protocol rules but not retained
  (since no surface shows them), while `kind`, `progress`, and `app` receive
  only the generic key/value syntax check and are ignored like unknown keys.
  `clear` without an id (or with an empty `id=`) removes everything; RIS and
  `replay` clear all records too.
- **Inferred results:** `clear` with a non-empty id removes that id and its `/`
  subtree, except that an addressed child record that was `working` becomes
  `done` and counts as an attention transition. opencode (and OpenTUI apps
  modelled on it) clears a session's record when it stops instead of
  reporting `done`, so this is the only way to see a finished session.
  Clearing a `blocked` record (an answered prompt) just removes it, and
  clearing the inferred `done` again removes it. Closing or cancelling a
  working session is indistinguishable and also shows as finished.
- **Rejections** are logged at debug with a reason naming the rule and key
  (`OSC 7501 report ignored: \`msg\` not base64`)—or byte count for oversized
  reports dropped before copying—never report text (note that the generic debug
  OSC dispatch summary still logs a bounded escaped preview of non-OSC-52
  payloads).
- **Query:** `7501;?` queues `ESC ] 7501 ; ? ST` (default states and kinds)
  through the ordinary response queue; nothing from a report is ever echoed.
- **Attention:** a record *entering* `blocked`, `done` or `error` raises the
  same flag as BEL; repeating a state does not.
- **Lifetime:** when `Tab::refresh_title` sees the foreground job end, or when
  an `OSC 133` command finishes (`D` after `C`) or a primary prompt starts
  (`A`), `end_job` drops `working`, `blocked` and `idle` records; `done`/`error`
  stay until the tab is seen (`acknowledge_status`).
- **Summary:** `ProgramStatus::summary` counts child records when any exist
  (the root is then the program's own summary of them) and otherwise the root,
  except a lone `idle` root: that is "nothing pending" (opencode at rest), not
  a task, and would otherwise badge every opencode tab permanently.

Parser tests include OpenTUI's own byte-exact encoder fixtures and opencode's
per-session record shapes; a drain test replays opencode's working → blocked →
working → clear lifecycle.

## Shell integration (OSC 133)

[`prompt.rs`](../../src/prompt.rs) interprets FinalTerm / `OSC 133` semantic prompt
marks (`A` prompt start, `B` prompt end / input start, `C` command executed /
output start, `D[;code]` command finished) without allocating or copying
payloads: optional parameters after `A`/`D` are scanned within bounded field
and byte budgets (`32` fields / `4 KiB`), and `cmdline=` payloads are ignored.

- **Primary screen only:** marks arriving while `grid.is_alt()` is active are
  ignored so fullscreen TUIs or nested multiplexers never corrupt primary
  scrollback marks or outer prompt-vs-job state; existing primary marks survive
  alt-screen round-trips untouched.
- **Addressing & bounds:** marks are stored separately from `Cell`/`Row`/`PackedChunk`
  in a strictly ascending `VecDeque<CommandMark>` capped at **4,096 marks** per
  terminal. Each mark records monotonic `abs_line = history_dropped + global_line`
  plus `Row::id`, so marks survive history compaction and eviction without
  rewriting rows or rebasing. Visible queries verify `Row::id`.
- **Lifecycle & deduplication:** `PromptPhase` tracks `Unknown`, `Prompt`
  (`A..B`), `Input` (`B..C`), `Executing` (`C..D`), and `AfterCommand`, plus
  `has_command_lifecycle` (true once `C` or `D` is seen). Continuation/right
  prompts (`k=c`/`s`/`r`) are ignored; same-line `A` redraws (`SIGWINCH`, ZLE,
  `Ctrl+L`) replace in place; `D` without a preceding `C` transitions to
  `AfterCommand` without attaching stale `$?` to an unexecuted prompt; exact
  margin output without a trailing newline (`pending_wrap`) keeps its final
  column on `D`.
- **Invalidation & view bump:** mark mutations call `grid.bump_view()` (not
  `bump()`), repainting gutter indicators without invalidating search caches.
  Eviction/`clear_scrollback` prune expired marks (keeping a running command
  until it finishes so surviving output stays selectable); width-changing
  primary reflows remap surviving marks' visual line indices by `Row::id`
  (deferred until alt-screen exit if resized while on the alternate screen);
  primary `ED 2`/`3`, `IL`/`DL`, non-full-region `SU`/`SD`/`RI`, and truncated
  trailing rows drop invalidated live marks while preserving `PromptPhase`; RIS
  and `replay` clear all marks and reset `PromptPhase` to `Unknown`. Primary
  `A` and post-`C` `D` synchronously call `ProgramStatus::end_job`.

## Decision: bound OSC before accumulation

With vte's enabled `std` feature, its apparent const-generic OSC size does not
bound the growable raw `Vec`. Handler-side rejection cannot protect an
unterminated or unsupported command. `BoundedParser` therefore guards entry/exit
transitions while leaving CSI/DCS/UTF-8 interpretation to vte and ordinary text
on its bulk feed path.

- Hard limit: **2 MiB of wire bytes after `ESC ]`**, counting number, separators,
  and ignored controls, excluding the terminator. Applies even with OSC 52 off.
- Overflow drops the underlying parser without dispatching a prefix, then
  discards until BEL, CAN, SUB, or ESC. Warn once per terminal, size only.
- **Any ESC** ends OSC and starts the next escape in the locked parser. Preserve
  that transition across overflow and buffer release; do not swallow a following
  CSI while looking only for `ESC \`.
- Raw/UTF-8 `0x9c` is data in vte's OSC state, not a discard terminator.
- A completed/cancelled command longer than **64 KiB** releases parser storage
  at that safe boundary. Smaller commands reuse capacity. This trades exceptional
  allocation traffic for lower retention without per-frame shrinking.
- Normal base64 transfer of 1 MiB clipboard text fits the raw bound, including
  usual wrapping. OSC 52 separately caps decoded bytes **and final UTF-8 text**
  at 1 MiB; invalid UTF-8 replacement expansion must not bypass the latter.

When changing vte, preserve callback-equivalence tests under identical chunking,
every-split overflow/recovery tests, and allocation bounds. Do not replace this
guard with substring filtering or feed normal output byte-by-byte.

## Cells, Unicode, and erase semantics

[`grid/cell.rs`](../../src/grid/cell.rs) stores a lead scalar, optional owned cluster
tail, width, semantic colors (`Color::Default`, `Color::Indexed(u8)`, or truecolor
`Color::Rgb`), attributes, and optional hyperlink ID. Width 1 is narrow, width 2
is a wide lead, and width 0 is its continuation placeholder. Continuation cells
carry no independent searchable/rendered text.

[`grid/unicode.rs`](../../src/grid/unicode.rs) and
[`grid/edit.rs`](../../src/grid/edit.rs) handle combining marks, ZWJ, regional
indicators, variation selectors, and skin tones. Ordinary nonjoining ASCII pairs
avoid allocation; non-ASCII boundary cases keep full grapheme logic. Boundary
inspection uses `GraphemeCursor` over stack-encoded scalars and a borrowed tail,
not owned/concatenated strings. Checking the first boundary preserves behavior
even for cells whose explicit width-zero append contains several graphemes.
Tails are `String`s, appended in place with amortized growth; history charges
their retained **capacity**, not length. Terminal
writes resolve continuation once, then use `put_fresh_char`; direct `put_char`
remains append-aware.

Ordinary ASCII overwrites have a guarded scalar path that avoids repeated width,
join and split-wide work and mutates a row once. Pending wrap, insert mode,
nontrivial previous clusters, wide targets and scrolled views take the general
path. It does not bypass the parser or change BCE, attributes, OSC 8, row IDs or
wrap semantics. SGR borrows vte's groups through a 32-slot stack index (vte 0.15's
complete parameter bound), including colon subparameters; color lookahead uses
fixed scratch rather than nested vectors. Reset still leaves OSC 8 active.

Pending wrap is deliberate: a fresh write can leave `Grid`'s cursor at `cols`.
`Terminal::print` holds a visual cursor at the margin and wraps only for the next
advancing character. A joining mark still attaches to the margin lead without
wrapping. Appending keeps the established width, avoiding retroactive placeholder
growth. Overwrites, edits, erases, and resize must repair split wide halves.

Two kinds of blank must remain distinct:

- **BCE erase cells:** current pen background, default foreground/attributes, no
  hyperlink. Used for ED/EL, inserted/deleted lines, scroll fills, and recycling.
- **Structural blanks:** `Color::Default` foreground/background for resize growth
  and fresh alternate storage. Default and ANSI 0–15 colors across live screens,
  pens, and scrollback resolve against the active theme at render time, while
  256-color cube/grayscale (`16..=255`) and truecolor RGB cells stay fixed.

The active OSC 8 hyperlink lives **outside `Pen`**. `SGR 0` does not end it; an
empty OSC 8 URI or full terminal reset does. The intern table is capped by count,
URI bytes, and total unique bytes; do not reuse IDs while retained cells reference
them.

Bounded-region operations rotate/fill storage in bulk and cap counts to affected
rows. Full-screen main-buffer upward scrolling still produces history for every
requested line; clamping it to viewport height would change behavior. REP expands
up to 16,384 `print` calls. Neither this nor long cluster appends is preempted by
the drain timer; see [remaining limits](memory.md#remaining-limits-and-follow-up-work).

## Versions and row identity

| Token | Meaning / consumer |
| --- | --- |
| `Grid::version` | Visual invalidation, including viewport/cursor state |
| `Grid::content_version` | Content-oriented invalidation for search; presentation-only paths use `bump_view` |
| `Row::{id, revision}` | Logical line and conservative mutation revision, independent of position |
| `RowView::identity()` | `(id, revision, (cols << 32) \| sub_row)` for projected visual rows |
| `history_dropped` | Cumulative visual rows leaving the global-front sequence; rebases selection/search |

Moving a row into history or compacting it preserves identity. Recycling storage
or cloning a `Row` creates a new ID. A retained allocation address is not a row
identity. Search captures identities; the shared snapshot uses projected keys to
avoid recopying unchanged rows. Grid counters are tab-local, so shared renderer
caches also need tab/session identity or content comparison.

## Decision: immutable compact logical-line history with lazy reflow

History is not another mutable live grid. Keeping every blank as a dense `Cell`
costs far more than its displayed text, and rewriting every history cell during
resize makes work scale with scrollback area and risks evicting history on
narrow shrinks. The current design stores **unwrapped logical lines** in
immutable chunks and computes visual-row wrapping lazily for the active width.

### Bounded storage batches

[`grid/history/storage.rs`](../../src/grid/history/storage.rs) accumulates a dense
tail of at most **32 logical lines or 256 KiB** of source cell capacities/cluster
tails per ordinary batch. Soft-wrapped rows scrolling off `live[0]` append onto
an unsealed open tail line (`open_wrap`) until their hard break arrives (or the
line splits cleanly at **16,384 cells** / `BATCH_BYTES` so newline-free floods
stay bounded). When `seal()` runs while an open tail is present, preceding closed
lines compact while only the single open line remains dense. A stopped output
stream retains only an accounted bounded tail. An individually oversized line
stays dense without copying it into a packer.

[`grid/history/packed.rs`](../../src/grid/history/packed.rs) preflights bounded
batches and packs only when savings reach **one eighth** of dense storage.
Otherwise it keeps the original lines. Packed chunks store variable-length
logical lines (trimmed of trailing default blanks, preserving styled blank
suffixes):

- Shared UTF-8 text plus indexed line identity/offset records; each 32-byte
  `PackedRow` stores cumulative `cell_end` and `special_end` plus a 1-bit
  `has_wide` flag in `text_cols_and_flags` (`text_cols < 2^30`), allowing
  unit-width lines to wrap in O(1) without inspecting specials.
- Sparse metadata preserving exact nontrivial cluster boundaries and widths;
  decoding never resegments text or guesses widths.
- Consecutive style runs that coalesce across line boundaries using cumulative
  cell indices, including hyperlink IDs.
- Implicit narrow-space text suffixes, while retaining their full styles.

Sparse records use **6 bytes** when a chunk's stored text fits 65,535 bytes,
maximum line length is at most 8,192 columns, and stored widths fit two bits. A
16-bit word holds the column, exact width, and cluster-tail-presence flag; two
16-bit offsets delimit the original UTF-8 cluster. The flag preserves even an
explicitly present empty tail. Preflight selects the original wider records
otherwise, without truncating offsets or unusual cell widths. This does not
change stored text, style runs, row identities, or visual wrapping.

Estimates and retained-capacity accounting use the selected record size. A
reusable chunk keeps only one record format's allocation; switching formats
releases the previous record buffer rather than adding another pool.

Preflight retains per-line text ends and up to 64 style runs in bounded stack
scratch. Common batches copy those runs directly, and pack only the text prefix,
avoiding a second full style scan and repeated suffix trimming. Higher-diversity
batches use the general packer/adaptive dense decision. There is no new retained
pool, eager resize rewrite, or relaxed source/savings budget.

Indexed lookup uses admission/visual order. Eviction expires **individual
logical lines** from the front, and resize pullback pops **individual logical
lines** from the back (`head..tail` on packed chunks). One partially expired
oldest chunk (and at most one partially popped newest chunk) remains fully
charged until its last line leaves.

### Non-destructive reflow and lazy visual wrapping

[`grid/reflow.rs`](../../src/grid/reflow.rs) is the single source of truth for
wrapping a logical line to `cols` (handling unit-width O(1) slicing, `WidePad`
margin breaks when a width-2 cluster hits `cols - 1`, and visual width-1
degradation at `cols == 1` while keeping stored wide pairs intact).

On `Grid::resize` / `Terminal::resize` (both window resize and `Cmd++`/`Cmd+-`/
`Cmd+0` zoom), orchestrated by [`grid/resize.rs`](../../src/grid/resize.rs):

- **History rewrap:** `History::rewrap(new_cols)` updates per-chunk `visual_first`
  and `visual_len` with zero heap allocations and zero sealed-payload rewrites
  (O(1) per chunk when `max_line_len <= new_cols && new_cols >= 2`, integer
  division for `!has_wide` lines, and sparse-specials walking for wide lines).
- **Live ↔ scrollback reflow (primary screen):** any open logical line
  straddling the scrollback/live boundary rejoins `live[0]`; trailing blank rows
  below `max(cursor.y, last_non_blank)` are dropped first; remaining live rows
  group into logical lines and re-wrap to `new_cols` with accurate `RowWrap`
  (`Soft` / `WidePad` / `None`). Overflow pushes up to `cursor.y` top visual rows
  into scrollback (preserving complete logical lines or an `open_wrap` prefix,
  never pushing the cursor row off-screen); underflow pulls visual rows back from
  the bottom of scrollback (except over empty rows below content such as after
  `clear`), appending structural blanks only after scrollback empties.
- **Cursor, saved cursor, and scroll anchor:** `cursor`, `Terminal::pending_wrap`
  at exact margins, and `saved_cursor` / `saved_main_saved_cursor` (`DECSC`,
  `CSI ? 1049 h/l`) follow their logical offsets across reflow. When scrolled up
  (`scroll_offset > 0`), the top visible line's `(logical_seq, cell_offset)`
  anchor keeps the same line pinned to the top of the viewport.
- **Alternate screen isolation:** active alternate screens (`vim`, `less`, `tmux`)
  never reflow—they crop/pad and repair split wide halves—while the saved primary
  screen and scrollback behind them still reflow so `exit_alt` and `dump_primary`
  see the new layout. Edits/erases on `live[0]` close `open_wrap` only on the
  primary screen (`!in_alt`).
- **Theme switches:** cells and `CellRef::DEFAULT_BLANK` structural padding store
  semantic `Color` values, so switching themes immediately recolors default and
  ANSI 0–15 cells (including `WidePad` and right-side padding) without rewriting
  sealed history, while preserving 256-color (`16..=255`) and truecolor RGB cells.

### One read abstraction and complete accounting

Render, search, links, dump, and copy consume `RowView`/borrowed `CellRef`.
Sequential scans (`view_rows`, `search::find_matches`, `SearchPanel::refresh`,
`dump_primary`) iterate through `for_each_global_line` in linear time without
per-row chunk seeks. Compact ASCII rows slice directly into packed UTF-8 text
for search (`RowView::ascii_text`); general scans borrow cluster tails. Only
visible rows decode into the existing shared snapshot. Some selection helpers
still materialize selected rows; never expand the whole history to scan it.

The line cap defaults to 10,000 **logical lines** and the per-tab byte budget to
128 MiB, so narrowing or zooming in never evicts scrollback due to increased
visual row counts. Accounting includes chunk/container capacities, tails, dead
prefixes/suffixes, and bounded recycling storage: dense buffers, one empty
row-header deque, and one evicted packed chunk. Release reusable storage before
evicting history under byte pressure. Clearing history or setting **either cap
to zero** releases chunks and pools. `history_dropped` advances by the evicted
visual row count even when a row is immediately discarded.

The live/alternate grid remains dense. `app::geometry::clamp_grid_size` is shared
by window, Grid, and PTY paths: per-axis limits, PTY `u16`, and a hard 1,048,576
logical cells per buffer all apply. These are not process-memory ceilings.

## Regression entry points

```sh
cargo test --locked term::
cargo test --locked grid::
```

Keep byte-split equivalence, pending-wrap Unicode, BCE, alt/margin isolation,
bulk-operation equivalence, row-ID recycling, eager-reference reflow/theme
equivalence, boundary split/pullback, scroll-anchor preservation, exact eviction,
zero-cap release, and accounting tests. See [performance](performance.md) for
release/memory probes and [memory](memory.md) for what their byte counters
exclude.
