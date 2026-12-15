#!/bin/sh
# Deterministic terminal scenes for scripts/capture_demo.py.
#
# Usage: session.sh STATE_DIR [--once]
#
# Each launch of this script (the first shell, a split pane, a new tab) claims
# the next slot number from STATE_DIR and draws that scene. It then stays alive
# until cometty quits so each pane keeps its tab title and cursor. No network,
# wall clock, or randomness: every recording shows the same output.
set -eu

STATE="${1:?usage: session.sh STATE_DIR [--once]}"
ONCE="${2:-}"
mkdir -p "$STATE"

# Claim the next scene with a small mkdir lock (the panes start in quick
# succession). A stale lock from a killed demo is reclaimed after a short wait.
lock="$STATE/lock"
waited=0
while ! mkdir "$lock" 2>/dev/null; do
    waited=$((waited + 1))
    if [ "$waited" -ge 200 ]; then
        rmdir "$lock" 2>/dev/null || true
        waited=0
    fi
    sleep 0.01
done
slot=1
if [ -f "$STATE/counter" ]; then
    slot=$(cat "$STATE/counter")
fi
printf '%s\n' "$((slot + 1))" > "$STATE/counter"
rmdir "$lock"

osc() { printf '\033]%s\007' "$1"; }
sgr() { printf '\033[%sm' "$1"; }
reset() { printf '\033[0m'; }

# Tokyo Night palette used by the demo theme.
fg='38;2;192;202;245'
muted='38;2;86;95;137'
blue='38;2;122;162;247'
purple='38;2;187;154;247'
cyan='38;2;125;207;255'
green='38;2;158;206;106'
yellow='38;2;224;175;104'
red='38;2;247;118;142'
dim='38;2;65;72;104'

title() { osc "2;$1"; }
prompt_text() {
    sgr "$blue"; printf '~/cometty'
    sgr "$muted"; printf ' main '
    sgr "$purple"; printf '❯ '
    reset
}
prompt_start() {
    osc '133;A'
    prompt_text
    osc '133;B'
}

scene1() {
    title 'cargo test | ~/cometty'
    sgr "$cyan"; printf '  ◆ '; sgr '1;'"$fg"; printf 'cometty'; reset; printf '\n'
    sgr "$muted"; printf '  fast, GPU-accelerated terminal\n\n'; reset

    prompt_start
    printf 'cargo test --workspace\n'
    osc '133;C'
    sgr "$green"; printf '  ✓'; reset; printf ' parser tests     '; sgr "$muted"; printf '12 passed\n'; reset
    sgr "$green"; printf '  ✓'; reset; printf ' grid & history   '; sgr "$muted"; printf '18 passed\n'; reset
    sgr "$green"; printf '  ✓'; reset; printf ' renderer tests   '; sgr "$muted"; printf ' 9 passed\n'; reset
    sgr "$green"; printf '  test result: ok'; sgr "$muted"; printf ' (39 passed)\n\n'; reset
    osc '133;D;0'

    prompt_start
    printf 'cargo clippy --all-targets\n'
    osc '133;C'
    sgr "$green"; printf '  ✓'; reset; printf ' 0 warnings\n\n'
    osc '133;D;0'

    prompt_start
    printf 'cargo fmt --check\n'
    osc '133;C'
    sgr "$green"; printf '  ✓'; reset; printf ' clean\n\n'
    osc '133;D;0'

    prompt_start
}

scene2() {
    title 'cargo build | ~/cometty'
    sgr "$cyan"; printf '  build progress\n'; reset
    sgr "$muted"; printf '  ──────────────────────────────\n\n'; reset

    printf '  parser      '
    sgr "$green"; printf '●●●●●●●●●●'; reset
    sgr "$muted"; printf '  100%%\n'; reset

    printf '  renderer    '
    sgr "$green"; printf '●●●●●●●●●●'; reset
    sgr "$muted"; printf '  100%%\n'; reset

    printf '  scrollback  '
    sgr "$green"; printf '●●●●●●●●'; sgr "$muted"; printf '○○'; reset
    sgr "$muted"; printf '   82%%\n'; reset

    printf '  tests       '
    sgr "$yellow"; printf '●●●●●●'; sgr "$muted"; printf '○○○○'; reset
    sgr "$muted"; printf '   61%%\n\n'; reset

    sgr "$muted"; printf '  4 packages\n'; reset
    sgr "$green"; printf '  ✓'; reset; printf ' 0 errors\n'
    sgr "$yellow"; printf '  ●'; reset; printf ' 1 test running\n\n'
    prompt_text
}

scene3() {
    title 'theme demo | ~/cometty'
    sgr "$cyan"; printf '  cometty'; sgr "$muted"; printf ' · tokyo-night\n\n'; reset

    printf '  '
    sgr "$blue"; printf '██████'
    reset; printf '  '; sgr "$muted"; printf '#7aa2f7'
    reset; printf '   '
    sgr "$purple"; printf '██████'
    reset; printf '  '; sgr "$muted"; printf '#bb9af7'
    reset; printf '   '
    sgr "$cyan"; printf '██████'
    reset; printf '  '; sgr "$muted"; printf '#7dcfff\n'; reset

    printf '  '
    sgr "$green"; printf '██████'
    reset; printf '  '; sgr "$muted"; printf '#9ece6a'
    reset; printf '   '
    sgr "$yellow"; printf '██████'
    reset; printf '  '; sgr "$muted"; printf '#e0af68'
    reset; printf '   '
    sgr "$red"; printf '██████'
    reset; printf '  '; sgr "$muted"; printf '#f7768e\n\n'; reset

    printf '  Cometty tabs show the running command.\n'
    printf '  cometty keeps split panes in sync.\n'
    printf '  Search cometty history with smart-case.\n'
    printf '  Click a link in cometty with Cmd+Click.\n\n'

    sgr "$muted"; printf '  syntax\n'; reset
    sgr "$purple"; printf '  fn'; reset; printf ' main() {\n'
    printf '      '
    sgr "$purple"; printf 'let'; reset; printf ' theme = '
    sgr "$green"; printf '"tokyo-night"'; reset; printf ';\n'
    printf '      '
    sgr "$cyan"; printf 'println!'; reset; printf '('
    sgr "$green"; printf '"hello from cometty"'; reset; printf ');\n'
    printf '  }\n\n'

    sgr "$green"; printf '  ✓ 39 passed'; reset
    sgr "$muted"; printf '   '; reset
    sgr "$yellow"; printf '● 1 running'; reset
    sgr "$muted"; printf '   '; reset
    sgr "$red"; printf '✗ 0 failed\n\n'; reset
    prompt_text
}

case "$slot" in
    1) scene1 ;;
    2) scene2 ;;
    3) scene3 ;;
    *)
        title "cometty | ~/cometty"
        sgr "$fg"; printf '  cometty demo\n'; reset
        printf '  pane %s\n' "$slot"
        ;;
esac

# Tell UI automation this scene is fully painted before it advances. The file
# name is written last (after rename) so the recorder never observes a partial
# marker.
marker="$STATE/ready.$slot"
printf 'ready\n' > "$marker.tmp"
mv "$marker.tmp" "$marker"

if [ "$ONCE" = "--once" ]; then
    exit 0
fi
# Stay in the foreground without burning CPU until cometty closes the PTY.
exec sleep 3600
