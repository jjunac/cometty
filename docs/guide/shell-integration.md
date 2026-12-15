# Shell Integration (`OSC 133`, `OSC 7`, `OSC 7501`)

Cometty supports standard terminal escape sequences that let your shell and CLI tools communicate prompt boundaries, working directories, and job status.

## Semantic prompts (`OSC 133`)

When your shell emits FinalTerm / `OSC 133` semantic prompt marks (`A` prompt start, `B` command input start, `C` command executed, `D;code` command finished), Cometty unlocks four features on the primary screen:

### 1. Prompt-to-prompt jumping

Jump directly between previous and next shell prompts in scrollback without scrolling manually:

- **macOS:** `Cmd+Up` / `Cmd+Down` (or **View → Previous Prompt / Next Prompt**)
- **Linux:** `Super+Up` / `Super+Down` or `Ctrl+Shift+Up` / `Ctrl+Shift+Down`

*(When a fullscreen TUI owns the alternate screen, `Ctrl+Shift+Up/Down` passes through to the application.)*

### 2. Left-gutter exit-status indicators

Each marked prompt row displays a slim colored indicator bar in the 6 pt left margin:

- **Green** — command succeeded (exit code `0`)
- **Red** — command failed (non-zero exit code)
- **Blue** — command is currently running

Hover any bar to inspect a tooltip with the exact exit code (for example, `Exit 127 · Click to select output`). You can configure or hide the gutter in **Settings → Terminal → Prompt exit indicators** (`[terminal] prompt_indicators`):

- `"all"` *(default)* — show green, red, and blue bars
- `"errors"` — show bars only for failed commands
- `"off"` — hide all bars and remove the 6 pt left gutter

### 3. Single-command output selection and copy

Isolate the output of a single command—excluding the prompt line itself and subsequent commands:

- **Click a left-gutter indicator bar** or **quadruple-click** anywhere inside a command or its output to select that command's output.
- Press `Cmd+Shift+A` (macOS) / `Super+Shift+A` (Linux) or choose **Edit → Select Command Output** to select the output of the latest command (or the command at the top of the viewport when scrolled up in history).
- Press `Cmd+Shift+C` (macOS) / `Super+Shift+C` (Linux) or choose **Edit → Copy Command Output** to copy that output straight to the system clipboard.

### 4. Accurate prompt-vs-job tracking

With `OSC 133` active, Cometty knows the exact moment a command starts (`133;C`) and returns to a prompt (`133;D` / `133;A`)—even for shell builtins, shell functions, async prompt helpers, or remote `ssh` sessions that also emit `OSC 133`. This keeps close-confirmation prompts, background-tab completion dots, and `OSC 7501` job status accurate.

---

## Configuring your shell for `OSC 133`

**Fish 3.4+** and prompt frameworks such as **Starship** (with `shell_integration` enabled) emit `OSC 133` marks out of the box.

### Zsh (`~/.zshrc`)

For stock **zsh**, add the following to `~/.zshrc`:

```zsh
_cometty_precmd() {
  local rc=$?
  if (( _cometty_cmd_ran )); then
    printf '\e]133;D;%d\a' "$rc"
    _cometty_cmd_ran=0
  fi
  printf '\e]133;A\a'
}
_cometty_preexec() {
  _cometty_cmd_ran=1
  printf '\e]133;C\a'
}
autoload -Uz add-zsh-hook
add-zsh-hook precmd _cometty_precmd
add-zsh-hook preexec _cometty_preexec
PS1="${PS1}%{\e]133;B\a%}"
```

### Bash (`~/.bashrc`, Bash 4.4+)

For **bash** (4.4 or newer, which supports `PS0`), add the following to `~/.bashrc`:

```bash
_cometty_prompt_cmd() {
  local rc=$?
  if [[ -n "$_cometty_cmd_ran" ]]; then
    printf '\e]133;D;%d\a' "$rc"
    _cometty_cmd_ran=
  fi
  printf '\e]133;A\a'
}
PS0='\[\e]133;C\a\]'
PROMPT_COMMAND="_cometty_prompt_cmd${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
PS1="${PS1}\[\e]133;B\a\]"
```

> **Tip:** In Bash, you can set `_cometty_cmd_ran=1` via a `DEBUG` trap if you want `D;code` emitted after executed commands; either way, Cometty automatically ignores any `133;D` that wasn't preceded by `133;C` (such as pressing Enter on an empty prompt).

---

## Working directory & program status

### Working directory (`OSC 7`)

Cometty automatically tracks each pane's working directory directly from the OS kernel process state—which is used for new splits, duplicate tabs, relative file link detection, and session restore—and also accepts standard `OSC 7` (`file://hostname/path`) working-directory reports for tab-title display (`$cwd`).

### Program status (`OSC 7501`)

Tools and AI coding agents (such as `opencode`) that implement the `OSC 7501` program-status protocol report their live state (`working`, `blocked` / waiting on user, `error`, `done`, `idle`) directly to Cometty. Cometty aggregates these records into per-tab status badges and triggers the unseen-tab attention glow when a session finishes or needs your input.
