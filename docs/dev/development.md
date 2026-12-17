# Development and verification

cometty is an edition-2024 Rust binary. Use a current stable toolchain with
Clippy and rustfmt. Dependencies/features are declared in
[`Cargo.toml`](../../Cargo.toml) and resolved in [`Cargo.lock`](../../Cargo.lock).

The executable is the default Cargo workspace member at the repository root.
First-party support crates live in [`libs/`](../../libs), currently
[`cometty-macros`](../../libs/cometty-macros). Third-party patches live in
[`vendor/`](../../vendor) and are not workspace members.

Start with the [architecture](architecture.md); consult
[AGENTS.md](../../AGENTS.md) for the short repository working rules.

## Build requirements

macOS builds use the installed system frameworks and Rust toolchain. On
Debian/Ubuntu, install the GUI development libraries:

```sh
sudo apt-get install -y libx11-dev libxkbcommon-dev libgl1-mesa-dev
```

Compilation/tests need the relevant platform libraries, but **building does not
launch a window or require a working GPU**. Running the application does:

```sh
cargo build --locked
cargo run --release --locked -- --theme tokyo-night
```

Do not launch `cargo run` in a headless session. `--help`/`--list-themes` resolve
before GUI setup; ordinary app startup creates a window, GPU surface, and shell.
For automated headless verification prefer the commands below.

## Releasing

`make release` runs [`scripts/release.py`](../../scripts/release.py) and turns the
current branch into a published release, in numbered steps:

- checks that HEAD is on the default branch (`main`, unless
  `RELEASE_ALLOW_BRANCH=1` / `--allow-branch` is passed) with no uncommitted
  changes, untracked files included,
- fetches the branch and tags from `RELEASE_REMOTE` (default `origin`) and
  refuses if the local branch is behind or has diverged; local commits that are
  only ahead are pushed with the release,
- builds a Conventional Commits changelog from commits since the last canonical
  `vX.Y.Z` tag (grouping `feat`, `fix`/`revert`, `perf`/`mem`, breaking changes,
  unmatched/non-conventional commits under Other Changes,
  and a collapsed `<details>` Maintenance section for `refactor`/`docs`/`build`/
  `ci`/`chore`/`test`/`style`), crediting external contributions inline across
  all sections (`(PR #N by @user)`, `(<sha> by @user)`, or plain author name
  when no GitHub username is resolved; resolved via GitHub API with offline git
  fallback, excluding the repo
  owner, inferred/configured maintainers, and bots; pass `RELEASE_MAINTAINERS`
  via `make release`, or `--no-github` / `--maintainer` directly to
  `scripts/release.py`),
  refusing if there are no new commits,
- renders the release notes in a framed terminal Markdown preview, presents an
  interactive version picker (`1. Major`, `2. Minor`, `3. Patch`, `4. Other:`
  with arrow-key/`1`–`4` selection and inline custom typing on `Other`,
  pre-selecting the Conventional Commits suggestion: `feat` → minor, breaking →
  major on `>=1.0.0` or minor on `0.x`, else patch;
  `RELEASE_BUMP=patch|minor|major` or `RELEASE_VERSION=X.Y.Z` overrides it, with
  a numbered fallback when `TERM=dumb`), and immediately shows a compact summary
  before asking for confirmation
  (`[y/N/e]`, where `e` opens the notes in `$VISUAL` / `$EDITOR` / `vi` and
  re-renders the preview;
  non-TTY runs require both `RELEASE_VERSION=X.Y.Z` and `RELEASE_YES=1`),
- writes the version to `Cargo.toml` and refreshes `Cargo.lock` offline via
  `cargo update --workspace --offline`,
- adds the finalized notes (including any `e` edit) to the top of
  [`CHANGELOG.md`](../../CHANGELOG.md) as `## X.Y.Z - YYYY-MM-DD`, refusing a
  version that already has an entry. The app embeds this file at compile time
  for its [What's new](../guide/sessions-and-updates.md#whats-new) window, so the entry must be part of
  the release commit, which the tagged CI build compiles. A failed release
  restores the file (or removes it if the release created it),
- runs `make verify` (`RELEASE_SKIP_VERIFY=1` skips it),
- commits `chore: release vX.Y.Z` (with `Cargo.toml`, `Cargo.lock`, and
  `CHANGELOG.md`), creates the annotated `vX.Y.Z` tag carrying
  the finalized release notes, and pushes branch and tag in one atomic push
  (with `RELEASE_WATCH=1` / `--watch`, tails the GitHub Actions workflow via `gh`).

The prompt rejects versions that are not canonical `X.Y.Z` (no leading zeros,
strictly greater than the current version) or whose tag already exists locally
or on the remote. A failed push leaves the commit and tag local and prints the
retry and undo commands. `RELEASE_DRY_RUN=1` runs the checks and prints the
changelog and plan without changing, committing, or pushing anything; refused
checks become warnings. `make changelog` previews unreleased notes at any time
(styled on an interactive terminal; pipe stdout or run
`python3 scripts/release.py changelog --raw` for raw Markdown).
`python3 scripts/release.py changelog --all-tags --output CHANGELOG.md`
rebuilds the whole file from the canonical `vX.Y.Z` tags (annotated tag notes,
else notes generated offline from the commits since the previous tag). It was
used once to backfill the file; rerun it only to repair history, and review the
diff, because it overwrites hand edits.
Pushing the tag triggers [`release.yml`](../../.github/workflows/release.yml),
which runs on a single `macos-latest` runner: it checks the tag against
`Cargo.toml`, runs the shared [`verify`](../../.github/actions/verify/action.yml)
composite action (avoiding a duplicate `ci.yml` run for `chore: release v*`
commits), builds both `aarch64` and `x86_64` release binaries in one
multi-target `cargo build` invocation, packages and verifies the universal
macOS bundle via `scripts/bundle-macos.sh --no-build`, and **publishes the
GitHub release directly** with the annotated tag's notes (falling back to
regenerating them from git history if a tag was pushed manually). Output is
colored on a terminal unless `NO_COLOR` is set.

### Reaching the updater and installer

Both the in-app [updater](update.md) and [`install.sh`](../../install.sh) read only
GitHub's latest published release, and skip drafts and prereleases. Because
`release.yml` publishes directly once all assets are uploaded (`gh release
create` uploads into a temporary draft before publishing), every installed copy
and new `install.sh` run sees the new version as soon as the release workflow
finishes; prereleases are never offered. Both rely on these names:

- the tag is exactly `vX.Y.Z` (no suffix, no leading zeros),
- the archive asset is `Cometty-<X.Y.Z>-macos-universal.zip`,
- the checksum asset is that name plus `.sha256`, as written by
  `scripts/bundle-macos.sh`,
- the update manifest asset is `latest.json` (`schema: 1`), generated by
  `scripts/release.py manifest` and uploaded alongside the archive and checksum
  so installed copies check updates via GitHub Releases / CDN instead of
  `api.github.com`.

Renaming any of these assets or changing the tag scheme breaks `install.sh` or
hides the release from installed copies.

### Manual update checklist

Automated tests do not cover these. Record each outcome here as a measured
result, not a guarantee.

GUI pass (`cargo run` and a bundled build, on a machine with a display):

- [ ] The notice sits at the bottom right, clear of the scrollbar.
- [ ] Its buttons never take keyboard focus or IME from the terminal, and
  typing continues in every tab while it is shown.
- [ ] "Later" hides the notice until relaunch.
- [ ] The Updates checkbox persists across a relaunch without visible reflow or
  re-shaping.
- [ ] **Settings → Updates → Check for updates** starts a check (even with
  automatic checks turned off), updates the status line live while the panel is
  open, disables itself while checking/staged, and does not save config.
- [ ] A failed download shows the Available notice with its reason, a failed
  feed check shows no notice, and both appear in the log panel under
  `cometty::update`.
- [ ] `make bench-idle` idle wakeups and the binary-size delta are recorded.

What's new (GUI; no network or release needed):

- [ ] With `~/.local/state/cometty/last-version` set to an older version
  (for example `0.3.3`), launching opens **What's new in Cometty X** listing
  every version since, newest first; the window is centered, movable, and
  resizable, and typing in the terminal still works.
- [ ] Closing it (button and title-bar `x`) updates `last-version` to the running
  version, and the next launch shows nothing. Quitting without closing shows it
  again.
- [ ] A missing `last-version` shows nothing and creates the file; links and
  **View on GitHub** open in the browser; **Maintenance** expands on click.
- [ ] **Help → What's New…** reopens the current notes without changing
  `last-version`, and the pointer cannot start a pane drag or reach tabs through
  the window.

Real update (needs a published test release, which changes the shared GitHub
release; macOS only):

- [ ] A copy in `/Applications` downloads, verifies, and stages the update.
- [ ] Within about 10 s of launch, an older bundle shows "Cometty X is
  available. Downloading…" (then "Verifying…", then the Ready notice), and
  "Later" hides it.
- [ ] "Restart to update" swaps, quits, relaunches the new version, and restores
  the session tabs; the previous bundle is removed after the relaunch.
- [ ] Whether macOS privacy (TCC) permissions are requested again.
- [ ] App Management `EPERM` on macOS 13+ returns to the Ready notice with the
  error and nothing changed.
- [ ] A translocated or read-only copy shows the move hint in notify-only mode.
- [ ] A second Dock-launched instance blocks the install.

## Packaging a macOS release

[`scripts/bundle-macos.sh`](../../scripts/bundle-macos.sh) builds a universal
(Apple Silicon + Intel) binary in a single multi-target `cargo build`
invocation (or `--arch arm64|x86_64`, via `BUNDLE_ARCH`), assembles
`dist/Cometty.app` from
[`packaging/macos/Info.plist`](../../packaging/macos/Info.plist), signs it ad-hoc
by default, and writes `Cometty-<version>-macos-<arch>.zip` plus a SHA-256
file. Pass `--no-build` to package already-compiled binaries under
`CARGO_TARGET_DIR` (used by [`release.yml`](../../.github/workflows/release.yml)
after building `aarch64` and `x86_64` in one multi-target Cargo call). Pass
`--identity "Developer ID Application: ..."` and `--notary-profile NAME` (or
`CODESIGN_IDENTITY` / `NOTARY_PROFILE`, plus `BUNDLE_VERSION` for
`CFBundleVersion`) for a hardened, notarized build; create the notary profile
once with
`xcrun notarytool store-credentials NAME --apple-id ... --team-id ...`. The
script reads the version from `Cargo.toml`, so run `make release` before
building a bundle for a tag. [`release.yml`](../../.github/workflows/release.yml)
runs the same script on `v*` tags and publishes the GitHub release directly.

The bundle ships a layered [`Assets.car`](../../assets/Assets.car) for the native
macOS 26+ icon and [`AppIcon.icns`](../../assets/AppIcon.icns) for earlier releases.
To update the artwork, open [`assets/AppIcon.icon`](../../assets/AppIcon.icon) in
Icon Composer, then run `./scripts/build-icons.sh` with Xcode selected (the
current assets were generated with Xcode 27.2). Commit both generated bundle
resources and `assets/icon-128.png`, the fallback rendition embedded for
unbundled runs. Packaging uses these checked-in assets. Keep
`LSMinimumSystemVersion` in the plist and the macOS floor in the README in sync.

## Recording the landing-page demo

[`scripts/capture_demo.py`](../../scripts/capture_demo.py) (`make capture-demo`)
records a deterministic tour of the real cometty window and encodes
`docs/public/demo/cometty-demo.gif`, which the VitePress home page renders on
the right side of the hero through the custom theme's `home-hero-image` slot
(`docs/.vitepress/theme/DemoFigure.vue`). The default `hero.image` is sized for
a logo, so the demo uses the slot with custom sizing instead.

The feature grid itself is `docs/.vitepress/theme/HomeFeatures.vue`, which replaces
VitePress's internal `VPHomeFeatures` through the `vite.resolve.alias` entry in
`docs/.vitepress/config.mts`. It renders the frontmatter `features` with
VitePress's own `VPFeature` in the left half and a performance card
(`docs/.vitepress/theme/BenchHighlights.vue`) in the right half on desktop.
On narrower screens the performance card stacks below the features. That card
shows compact bar charts from the published benchmark data (see
[performance](performance.md#cross-terminal-comparison-macos)). The alias depends on
VitePress's internal file name, so check the home page after a VitePress upgrade.

Site colors live in `docs/.vitepress/theme/style.css`. The accent is the logo's
comet cyan (the same palette as the landing page's `CometSky.vue`), and dark mode
uses Tokyo Night's background and surface colors from `src/theme.rs`. Keep link
text at WCAG AA contrast and brand buttons readable with white text when changing them.
The same stylesheet widens VitePress's navbar search button on desktop without
changing the mobile icon or the search dialog.

The capture launches the release binary (`target/release/cometty`; `--no-build`
skips the build) with a throwaway `HOME`, config, and XDG state directory. Its
confined config fixes Tokyo Night, 15 pt monospace, a 960x640 window, no cursor
blink, no session restore, no updates, no tab tooltips and `confirm_close =
"never"`. Every pane or tab runs [`scripts/demo/session.sh`](../../scripts/demo/session.sh),
which claims the next scene from a lock-protected counter in that state directory
and paints that scene after emitting OSC 2 titles and OSC 133 marks. The script
then waits for readiness markers while driving a fixed keystroke timeline:
split right (`Cmd+D`), new tab (`Cmd+T`), search (`Cmd+F`), type `cometty`,
Enter, Esc, and back to tab 1 (`Cmd+1`). It records the placed window region
with `screencapture -v -V ... -R`, trims the raw movie to the measured end of
the interaction, and converts it at 12 fps / 1100 px wide with ffmpeg's
difference-aware palettegen/paletteuse to keep the GIF small. The raw movie
stays under `target/demo/` only with `--keep-raw`; the temporary home and
cometty process are cleaned up on exit.

Requirements: macOS with a live display/GPU, `ffmpeg`, `swiftc` (the script
compiles the existing `scripts/compare/termlat.swift` helper for window lookup,
placement, activation, and permission checks), and **Accessibility + Screen
Recording** permission for the host terminal (System Settings > Privacy &
Security; restart the terminal after granting). This is a manual,
display-backed capture aid like the GUI checks above — it cannot run in CI or
headless tests. Regenerate and commit the GIF after user-visible UI changes.
`scripts/test_capture_demo.py` covers the script's pure helpers, shell syntax,
and that the three scenes stay narrow enough for the split-pane layout.

## Documentation site

The VitePress site in `docs/` builds with `make docs-build` (or
`npm --prefix docs run docs:build`) into `docs/.vitepress/dist`, while
`make docs-dev` runs the local dev server. After VitePress finishes, the build
runs [`docs/scripts/stage-install.mjs`](../../docs/scripts/stage-install.mjs) to
copy the repository-root [`install.sh`](../../install.sh) to
`.vitepress/dist/install.sh`, so the deployed site serves the current installer
without a duplicate copy in `docs/`. `make docs-check` builds the site and runs
`wrangler deploy --dry-run` to validate the deployment config.

Deployment uses Cloudflare Workers Static Assets configured in
[`docs/wrangler.jsonc`](../../docs/wrangler.jsonc): Worker name `cometty`, asset
directory `.vitepress/dist`, `auto-trailing-slash` HTML handling, the VitePress
`404.html` for unknown paths, and a Worker Custom Domain for
`cometty.jjunac.com`, which serves both the docs and the installer at
`/install.sh`. No Worker script or `base` path is needed because the site is
served from the domain root. `docs/.node-version` pins Node 24 for Workers
Builds. A Custom Domain makes Cloudflare create the proxied DNS record and
certificate for the hostname.

One-time Cloudflare setup: connect `jjunac/cometty` to a Workers Builds project
with root directory `docs`, build command `npm ci && npm run docs:build`, and
deploy command `npx wrangler deploy`. If branch builds filter watched paths,
include both `docs/**` and `install.sh`, and optionally enable non-production
branch builds for preview URLs. The site is served at
`cometty.<account-subdomain>.workers.dev`; the checked-in `routes` entries
attach the custom domains on deploy (the dashboard's Domains & Routes section
shows them). For a local deploy, authenticate Wrangler (`wrangler login`) and
run `make docs-deploy`.

[`docs.yml`](../../.github/workflows/docs.yml) verifies pull requests and `main`
pushes that touch `docs/`, `install.sh`, or the workflow: it installs the locked
dependencies, builds the site, and runs the Wrangler dry-run. It is separate
from `ci.yml`, which skips docs-only changes.

## Routine checks

`make verify` runs the local gate in order:

```sh
cargo test --locked --workspace
sh -n install.sh
python3 -B -m unittest discover -s scripts -p 'test_*.py'
cargo check --locked
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo fmt --all --check
git diff --check
```

`make fmt` rewrites formatting; `verify` only checks it. `make test-scripts`
runs the `install.sh` syntax check and offline script tests (`scripts/test_*.py`)
on their own. `make help` lists the
remaining targets: build/run, release tagging, the headless benchmark, the
cross-terminal comparison, the idle probe, opt-in probes, profiling, bundling,
and locked dependency inventories. Those preserve
the commands and limitations documented here and in [performance](performance.md).

[CI](../../.github/workflows/ci.yml) runs a single `verify` job on `macos-latest`
for `main` pushes and pull requests (cancelling superseded PR runs, skipping
docs/asset-only commits via `paths-ignore` for `**/*.md`, `docs/**`, `logo.svg`,
and `.gitignore`, and skipping `chore: release v*` pushes,
which [`release.yml`](../../.github/workflows/release.yml) verifies itself).
Both workflows invoke the shared
[`verify`](../../.github/actions/verify/action.yml) composite action
(`cargo fmt --all --check`, `sh -n install.sh`,
`python3 -B -m unittest discover -s scripts -p 'test_*.py'`,
`cargo clippy --locked --workspace --all-targets -- -D warnings`, and
`cargo test --locked --workspace`, with `CARGO_PROFILE_DEV_DEBUG=line-tables-only` shared
across Clippy and tests) and a single `macos-verify` Cargo cache (`save-if:
false` on release tags so tag runs restore `main`'s cache without uploading
dead tag-scoped entries). Linux/Windows/backend branches exist,
but CI does not establish non-macOS build/runtime coverage. `--offline` is
optional only when dependencies are already cached.

Ordinary tests need no display, GPU, or external service. Unix lifecycle tests
do spawn/clean up short-lived local children and use real PTYs. Process-wide
thread/descriptor assertions execute in an isolated subprocess. Other model,
egui layout, and frame-boundary tests run headlessly; they are not evidence of
windowed/GPU correctness.

Update tests never touch the network: release feeds, checksums, and archives
come from fixtures and in-memory fakes. On macOS only, extraction and swap
integration tests run the real `/usr/bin/ditto` and `renamex_np` on temporary
directories; elsewhere those paths are checked to report unsupported.

Six probes are opt-in: release headless benchmarks, exact-corpus parser and
layout diagnostics, scheduling under load, retained-glyph pixel equivalence,
and failed-upload native-resource recovery.
See [performance](performance.md) for their exact names/commands and limitations.
Do not run all `--ignored` tests indiscriminately without a working GPU.

## Match tests to the change

| Area | Useful test filters / invariants |
| --- | --- |
| Terminal parsing / Unicode | `term::`, `grid::`, `input::`: every-byte split equivalence, pending wrap, wide repair, BCE, modes/replies |
| History / resize | `grid::history::`, `app::geometry::`: eager-reference equivalence, IDs, capacities/pools, row eviction, zero caps, PTY-size agreement |
| Transport / lifecycle | `pty::`, `app::scheduling::`, `app::pty_io::`: notification races, fairness, shared budget, FIFO/reply reserve, cancellation/reaping |
| Text / frames | `renderer::`: named-font resolution, cached/uncached complex shaping fingerprints, run/advance capacity bounds, prepared-key invalidation, pins, upload/submit/free order on every returned outcome |
| Search / selection / links | `search::`, `selection::`, `links::`, `app::search::`, `app::tab::`: projected columns, eviction/recycling, security gates, no background reveal |
| Tab reordering | `tabbar::`, `renderer::tabbar_ui::`, `app::tab::`, `app::mouse::`, `app::scheduling::`, `app::session::`: gesture/preview/drop, stable identity, capture/cancellation, overflow/idle, preserved caches/transport/drain cursor, saved order |
| Updates | `update::`, `app::update::`, `renderer::update_ui::`: version/asset rules, checksum-before-archive order, staged-digest reuse, staging/lock, swap fallback, instance counting, stale job ids, focus-free notice |
| Installer & release scripts | `make test-scripts` (`scripts/test_install.py`, `scripts/test_release.py`, `scripts/test_bundle.py`): `install.sh` syntax, redirect/version/checksum/bundle/signature/running-app/fallback/rollback checks, release version/changelog/tag helpers, `bundle-macos.sh` syntax, `--no-build`, and multi-target invocation checks |
| What's new | `whatsnew::`, `app::whatsnew::`, `renderer::whatsnew_ui::`, `app::menu::`: entry parsing, the show/record rule, the embedded-changelog-covers-the-running-version guard, marker read/write and never-downgrade, Markdown subset, click-only controls, menu gating |
| Panels / settings / logs | `app::settings::`, `app::persistence::`, `logbuf::`, `logging::`, `renderer::log_ui::`: generation ordering, bounded indexing, independent filters, focus and fixed-height rows |

For memory/parser or optimization changes, also run the relevant tests with
`--release`. CI should assert state equivalence, work counts, and resource bounds,
not noisy microsecond speed thresholds. Report a blocked probe as blocked, never
as passed based on a nearby mocked test.

## Manual verification

Changes to event dispatch/rendering need a display-backed pass in addition to
headless tests:

- Keyboard: terminal Tab/arrows/Enter; dead-key/IME commits before/after search,
  log filters, and settings; no invisible text field retaining focus.
- macOS menu bar: open **Cometty**, **Shell**, **Edit**, **View**, **Window**,
  and **Help**; verify Help search finds commands and Window lists system tiling
  items; test `⌘C`/`⌘V`/`⌘X`/`⌘A` inside the Find bar, Settings inputs, Logs
  filter, and terminal (primary + alt screen); verify holding `⌘W` does not
  cascade-close tabs, `⇧⌘W` closes the window and saves the session, `⌘K` clears
  scrollback (disabled in `vim`), clicking the active **View → Theme** keeps its
  checkmark, **Cometty → Check for Updates…** opens Settings → Updates and
  starts a check, and editing an `[input]` shortcut updates menu accelerators
  live.
- Search: open/re-focus, navigation without losing query focus, smart case,
  Unicode-wide highlights, eviction while streaming, close and resume typing.
- Mouse/chrome: selection/word/line dragging, scrollbar fade and stationary idle,
  link modifier/click before mouse reporting, Shift override, tooltips/animations.
- Tabs: drag first/middle/last in both directions, activate an inactive source,
  crowded-strip edge/trackpad scrolling, click/×/+, Esc/outside/focus-loss
  cancellation, source/other shell exit during a drag, resize/DPI mid-drag,
  hover `↓` on active/inactive/lone foreground tabs, replacement prompt cwd,
  tray peek/↑/×, clicking back to the only foreground tab and resuming input,
  macOS empty-titlebar dragging/zoom (tab bodies, ×, ↓ and + must never move the
  window), system tiling/fullscreen/display changes, search/terminal Tab and IME
  afterward, and saved order after quit/restore. Headless widget tests do not
  replace this native pass.
- Window: resize/DPI, one↔many tabs (macOS always reserves the titlebar), fullscreen
  one-pixel workaround, minimize/occlude/restore, surface recovery and sync timeout.
- Settings: live edits/resets, CLI theme precedence, custom path, save failure,
  close/shutdown flush. Logs: display versus record filters and explicit Copy.
- PTY: earlier/background floods with active input, shell exit/tab removal,
  nonreading paste admission, and repeated close without lingering children/workers.
- Program status/attention: opencode's `OC | <session>` label while it runs and
  the template again after quitting; a permission prompt in a background strip
  tab, a parked tab (tray), and the active tab with the window unfocused (pulse,
  then steady glow; cleared on activate/peek/unpark/refocus); badge counts with
  two sessions; `printf '\a'` from a background tab; `static`/`off` modes; a
  prompt-titling shell (oh-my-zsh) and `ssh` titles; the log panel showing
  `7501 (program status)` handled; and no frames once the glow settles.

Use [performance profiling](performance.md#display-backed-profiling) for frame,
latency, power, or native-memory claims. Historical headless measurements did not
verify those outcomes.

## Dependency-sensitive decisions

Inspect the **locked** dependency source/features before changing parser or GPU
lifetime assumptions. Useful feature inventories:

```sh
cargo tree --locked -e features -i vte
cargo tree --locked -e features -i cosmic-text
```

In this configuration vte's `std` raw-OSC vector needs the application guard,
cosmic-text's `shape-run-cache` feature is enabled through the local patch in
[`vendor/cosmic-text`](../../vendor/cosmic-text/PATCHES.md) (with explicit
512-entry / 2 MiB admission), and glyphon preparation
uses uncached Swash rasterization with its own atlas. Do not diagnose unbounded
caches merely from a dependency type that the actual call path does not populate.
Revalidate these assumptions on upgrades, especially atlas `trim`/pinning,
wgpu staging submission, and egui texture destruction semantics.

Keep documentation by subsystem: update the relevant reference in `docs/dev/`
when technical architecture or limits change, and update the user documentation
in `docs/guide/` whenever user-visible behavior, workflows, shortcuts, or
config keys change. Keep the root README concise for installation and everyday
use, put detailed user workflows in the [User Guide](../guide/index.md) and
config keys in [Configuration](../guide/configuration.md), and put
build/contributor guidance, source maps, sequence internals, profiling, tests,
and agent rules in [CONTRIBUTING.md](../../CONTRIBUTING.md), here, or in
`AGENTS.md`.
