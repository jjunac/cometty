//! Tab-bar / gutter geometry, title template interpolation, and pure tab
//! indexing/visibility helpers.

use crate::config::{Config, TabbarConfig};

/// Tab-bar height in logical points for `tab_count` tabs: hidden when
/// there is a single tab (or none) — except on macOS, where the strip
/// lives inside the OS titlebar (transparent titlebar + fullsize content
/// view, Brave-style) and is always shown so terminal content never
/// slides under the traffic lights. `tab_count` is the total including
/// parked tabs: one foreground tab plus one parked tab keeps the strip
/// (and its tray badge) visible.
pub fn bar_height_points(tab_count: usize, config: &TabbarConfig) -> f32 {
    if tab_count <= 1 && !cfg!(target_os = "macos") {
        0.0
    } else {
        config.height
    }
}

/// Tab-bar height in physical pixels for a given scale factor and tab count.
pub fn tab_bar_px(scale: f32, tab_count: usize, config: &TabbarConfig) -> f32 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    bar_height_points(tab_count, config) * scale
}

/// Terminal-area height: window height minus the tab bar, at least 1px.
/// On non-macOS platforms the bar is hidden for a single tab, so the grid gets
/// the full height; macOS keeps the titlebar strip visible.
pub fn term_height_px(window_h: u32, scale: f32, tab_count: usize, config: &TabbarConfig) -> u32 {
    (window_h as f32 - tab_bar_px(scale, tab_count, config)).max(1.0) as u32
}

/// Left prompt-indicator gutter width in physical pixels (snapped to whole
/// device pixels; `0.0` when `[terminal] prompt_indicators = "off"`).
pub fn prompt_gutter_px(scale: f32, config: &crate::config::TerminalConfig) -> f32 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let pts =
        crate::prompt::PromptIndicatorMode::from_config(&config.prompt_indicators).gutter_points();
    (pts * scale).round()
}

/// Terminal-area width: window width minus the left prompt gutter, at least 1px.
pub fn term_width_px(window_w: u32, scale: f32, config: &crate::config::TerminalConfig) -> u32 {
    (window_w as f32 - prompt_gutter_px(scale, config)).max(1.0) as u32
}

/// Label inputs for one tab, resolved from the terminal and the kernel.
pub struct TitleVars<'a> {
    /// Shell-reported `OSC 0/1/2` title (empty when the shell sets none).
    pub title: &'a str,
    /// Foreground process basename, when the kernel could report one.
    pub command: Option<&'a str>,
    /// Working directory: shell-reported `OSC 7` or the shell process's
    /// kernel cwd (see [`preferred_cwd`]), `~`-shortened.
    pub cwd: Option<&'a str>,
    /// 0-based tab index; the `$tab` variable is 1-based.
    pub tab: usize,
}

/// Render `[tabbar] title_format` without `max_label_chars` truncation, along
/// with whether it fell back to `"Tab N"`. Shared by [`format_title`] and the
/// tab hover tooltip so both follow the exact same variable/fallback rules.
pub(super) fn format_title_parts(vars: &TitleVars, config: &TabbarConfig) -> (String, bool) {
    let tab = (vars.tab + 1).to_string();
    let rendered = interpolate(
        &config.title_format,
        &[
            ("title", vars.title),
            ("command", vars.command.unwrap_or("")),
            ("cwd", vars.cwd.unwrap_or("")),
            ("tab", tab.as_str()),
        ],
    );
    let text = rendered.text.trim();
    if text.is_empty() || (rendered.referenced > 0 && rendered.filled == 0) {
        return (format!("Tab {}", vars.tab + 1), true);
    }
    (text.to_string(), false)
}

/// Render `[tabbar] title_format` for one tab.
///
/// Literal text (separators, brackets, spacing) is preserved verbatim;
/// `$title` / `$command` / `$cwd` / `$tab` are interpolated and missing
/// sources expand to nothing. When the template references variables but
/// none has a value (a fresh tab before its shell reports anything, or a
/// platform without process introspection), the label falls back to
/// `Tab N`; `max_label_chars` truncation is applied last.
pub fn format_title(vars: &TitleVars, config: &TabbarConfig) -> String {
    let (text, fallback) = format_title_parts(vars, config);
    if fallback {
        text
    } else {
        truncate_label(&text, config.max_label_chars)
    }
}

/// [`interpolate`] result: rendered text plus how many known variables the
/// template referenced and how many of those had a non-empty value.
struct Rendered {
    text: String,
    referenced: usize,
    filled: usize,
}

/// Substitute `$name` and `${name}` tokens from `vars`.
///
/// `${name}` delimits a variable when more text follows (`${tab}st`);
/// `$$` is a literal `$`. Unknown names and lone `$`s stay literal, so a
/// typo shows up in the label instead of vanishing. Substitution is a
/// single pass: a `$` inside a value is never re-scanned.
fn interpolate(template: &str, vars: &[(&str, &str)]) -> Rendered {
    let lookup = |name: &str| {
        vars.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| *value)
    };
    let chars: Vec<char> = template.chars().collect();
    let mut out = Rendered {
        text: String::with_capacity(template.len()),
        referenced: 0,
        filled: 0,
    };
    let push_var = |out: &mut Rendered, value: &str| {
        out.referenced += 1;
        if !value.is_empty() {
            out.filled += 1;
        }
        out.text.push_str(value);
    };
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '$' {
            out.text.push(chars[i]);
            i += 1;
            continue;
        }
        match chars.get(i + 1) {
            Some('$') => {
                out.text.push('$');
                i += 2;
            }
            Some('{') => match chars[i + 2..].iter().position(|&c| c == '}') {
                Some(offset) => {
                    let name: String = chars[i + 2..i + 2 + offset].iter().collect();
                    match lookup(&name) {
                        Some(value) => push_var(&mut out, value),
                        None => out.text.extend(&chars[i..=i + 2 + offset]),
                    }
                    i += offset + 3;
                }
                // Unterminated `${`: keep the `$` literal, scan on.
                None => {
                    out.text.push('$');
                    i += 1;
                }
            },
            Some(_) => {
                let start = i + 1;
                let mut end = start;
                while let Some(&c) = chars.get(end) {
                    if c == '_' || c.is_ascii_alphanumeric() {
                        end += 1;
                    } else {
                        break;
                    }
                }
                let ident: String = chars[start..end].iter().collect();
                let ident_starts = ident.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic());
                if ident_starts {
                    match lookup(&ident) {
                        Some(value) => push_var(&mut out, value),
                        None => out.text.extend(&chars[i..end]),
                    }
                    i = end;
                } else {
                    // `$5`, `$-`, … stay literal.
                    out.text.push('$');
                    i += 1;
                }
            }
            None => {
                out.text.push('$');
                i += 1;
            }
        }
    }
    out
}

/// Ellipsis-truncate to `max_chars` characters (at least one).
pub(super) fn truncate_label(label: &str, max_chars: usize) -> String {
    let max_chars = max_chars.max(1);
    if label.chars().count() <= max_chars {
        return label.to_string();
    }
    let kept: String = label.chars().take(max_chars - 1).collect();
    format!("{kept}…")
}

/// Source precedence for the `$cwd` label variable.
///
/// While a job owns the terminal, the shell's `OSC 7` wins: an integrated
/// remote (`ssh`) or nested shell reports its own directory, which the
/// local kernel query cannot see. The shell's kernel cwd is the fallback
/// and never the job's own cwd — `ls -R` / `find` walk with `fts(3)`,
/// which `chdir`s through the tree and would flicker the label.
///
/// While the shell itself owns the terminal its kernel cwd is
/// authoritative: a live query beats an `OSC 7` left behind by a job that
/// has since exited (a file manager, a remote shell) when the local shell
/// emits none.
pub fn preferred_cwd<'a>(
    osc7: Option<&'a str>,
    kernel: Option<&'a str>,
    shell_foreground: bool,
) -> Option<&'a str> {
    if shell_foreground {
        kernel.or(osc7)
    } else {
        osc7.or(kernel)
    }
}

/// Local base directory for resolving relative path links.
///
/// While a foreground job emitted a live `OSC 7`, a local host's directory
/// wins (nested local shells, local file managers), while a remote host's
/// `OSC 7` suppresses local fallback so remote relative paths cannot resolve
/// against a local directory.
pub fn local_cwd_for<'a>(
    osc7: Option<&'a str>,
    osc7_is_local: bool,
    shell_cwd: Option<&'a str>,
    shell_foreground: bool,
) -> Option<&'a str> {
    if !shell_foreground {
        if let Some(dir) = osc7 {
            return osc7_is_local.then_some(dir);
        }
        return shell_cwd;
    }
    shell_cwd.or_else(|| osc7.filter(|_| osc7_is_local))
}

/// Whether the terminal is owned by a foreground job rather than the shell
/// prompt. An unknown shell pid still counts a known foreground group as
/// running; no foreground group at all is the prompt.
pub(crate) fn job_is_running(pgid: Option<i32>, shell_pid: Option<i32>) -> bool {
    match (pgid, shell_pid) {
        (Some(pgid), Some(shell)) => pgid != shell,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// Combine `OSC 133` prompt lifecycle with kernel `tcgetpgrp`.
///
/// - `Unknown`: no `OSC 133` observed yet — falls back completely to `tcgetpgrp`.
/// - `Executing`: always running (covers shell builtins, loops, remote SSH
///   commands, and platforms without Unix `tcgetpgrp`).
/// - `Prompt`: always idle at prompt (async prompt workers never flash running).
/// - `Input` / `AfterCommand`: idle once `C`/`D` lifecycle has been observed
///   (including integrated remote SSH prompts); partial `A`/`B`-only shells
///   still fall back to `tcgetpgrp`.
pub(crate) fn job_is_running_with_prompt(
    pgid: Option<i32>,
    shell_pid: Option<i32>,
    phase: crate::prompt::PromptPhase,
    has_command_lifecycle: bool,
) -> bool {
    match phase {
        crate::prompt::PromptPhase::Unknown => job_is_running(pgid, shell_pid),
        crate::prompt::PromptPhase::Executing => true,
        crate::prompt::PromptPhase::Prompt => false,
        crate::prompt::PromptPhase::Input | crate::prompt::PromptPhase::AfterCommand => {
            if has_command_lifecycle {
                false
            } else {
                job_is_running(pgid, shell_pid)
            }
        }
    }
}

/// Whether an `OSC 7` report is live for the current foreground job.
///
/// While a job owns the terminal only a report emitted since the shell
/// last had control counts — an integrated `ssh`/nested shell or a file
/// manager reporting as it runs. A leftover from a finished job (a remote
/// path after `ssh` exits, a file manager's last directory) must not
/// resurface during the next job. At the prompt the shell's own report is
/// always current.
pub fn osc7_is_live(reported: u64, baseline: u64, shell_foreground: bool) -> bool {
    shell_foreground || reported != baseline
}

/// Whether the user is looking at tab `index`: it is the displayed tab (a
/// foreground tab or an in-place peek) and the window has focus. Parked
/// tabs, other strip tabs, and everything while the window is in the
/// background are unseen.
pub(crate) fn tab_is_seen(index: usize, active: usize, focused: bool) -> bool {
    index == active && focused
}

/// Whether the `OSC 0/1/2` title was set by the job that owns the terminal,
/// so it may replace `[tabbar] title_format` (`live_title`). Never at the
/// prompt (`at_prompt`): shells that title every prompt keep the template,
/// and a title a finished job left behind (`version == baseline`) does not
/// resurface.
pub fn title_is_live(version: u64, baseline: u64, at_prompt: bool, title: &str) -> bool {
    !at_prompt && version != baseline && !title.is_empty()
}

/// Map an old `active` tab index across removal of `removed` indices.
///
/// Counts how many removed tabs sat before `active` and shifts it down
/// accordingly, clamping to the surviving range. When `active` itself
/// was removed this lands on the tab that slid into its slot (or the
/// new last tab when the old last tab went away).
pub(crate) fn active_after_removals(active: usize, removed: &[usize], new_len: usize) -> usize {
    if new_len == 0 {
        return 0;
    }
    let shift = removed.iter().filter(|&&i| i < active).count();
    active.saturating_sub(shift).min(new_len.saturating_sub(1))
}

/// Next active index when cycling by `delta` with wrap-around
/// (`+1` next, `-1` prev). Returns `active` when there is nothing to
/// cycle (`len < 2`).
pub(crate) fn next_tab_index(active: usize, len: usize, delta: isize) -> usize {
    if len < 2 {
        return active;
    }
    (active as isize + delta).rem_euclid(len as isize) as usize
}

/// OS window title for the active tab: the shell's OSC title when set,
/// otherwise the app name from config.
pub fn window_title_for<'a>(osc_title: &'a str, config: &'a Config) -> &'a str {
    if osc_title.is_empty() {
        &config.window.title
    } else {
        osc_title
    }
}
