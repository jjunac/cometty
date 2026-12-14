//! URI allowlisting, executable/bundle reveal guardrails, custom file opener
//! expansion, and detached platform opener spawning.
//!
//! Intentionally independent of `crate::grid` so callers that only open web
//! URIs (updater, menu, what's-new) do not depend on grid link detection.

use std::path::{Path, PathBuf};

use crate::config::LinksConfig;

use super::types::{
    FileTarget, LinkTarget, MAX_URI_CHARS, Platform, is_windows_drive_path, platform,
};

/// URL schemes allowed through the web-only opener ([`sanitize_uri`] /
/// [`open_command`] / [`open`]). Local `file://` links go through the separate
/// `parse_file_uri` / [`open_target`] path with host, existence, and
/// executable guardrails.
const ALLOWED_SCHEMES: [&str; 4] = ["http", "https", "ftp", "mailto"];

/// macOS bundle / launcher / installer extensions that must be revealed in
/// Finder instead of launched. Checked case-insensitively on both the clicked
/// path and its canonical target (including directory bundles like `.app`).
const MACOS_BUNDLE_EXTS: &[&str] = &[
    "app",
    "command",
    "tool",
    "action",
    "workflow",
    "scpt",
    "scptd",
    "applescript",
    "osa",
    "osax",
    "pkg",
    "mpkg",
    "dmg",
    "iso",
    "terminal",
    "inetloc",
    "webloc",
    "fileloc",
    "prefpane",
    "qlgenerator",
    "kext",
    "plugin",
    "bundle",
    "xpc",
    "appex",
    "mobileconfig",
    "jar",
];

/// Linux desktop/installer/executable package extensions revealed instead of
/// launched.
const LINUX_BUNDLE_EXTS: &[&str] = &[
    "desktop",
    "appimage",
    "flatpakref",
    "snap",
    "run",
    "deb",
    "rpm",
    "jar",
];

/// Windows executable, script, shortcut, and installer extensions revealed
/// instead of launched.
const WINDOWS_BUNDLE_EXTS: &[&str] = &[
    "exe", "bat", "cmd", "com", "msi", "msp", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf",
    "wsh", "scr", "pif", "lnk", "hta", "reg", "cpl", "inf", "msc", "url", "jar",
];

/// Strip control characters (ESC/BEL could smuggle sequences into an
/// opener) and validate the scheme against [`ALLOWED_SCHEMES`]. `None` = refuse.
///
/// Strictly web-only (`http`, `https`, `ftp`, `mailto`). `file://` URIs are
/// handled separately through `parse_file_uri` and [`open_target`].
pub fn sanitize_uri(uri: &str) -> Option<String> {
    let cleaned: String = uri.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URI_CHARS {
        return None;
    }
    let scheme = trimmed.split_once(':')?.0.to_ascii_lowercase();
    if !ALLOWED_SCHEMES.contains(&scheme.as_str()) {
        return None;
    }
    Some(trimmed.to_string())
}

/// Argv for opening a web `uri` on `platform`, or `None` when refused.
/// The URI is passed as a single argument (no shell), so no escaping is
/// needed on macOS/Linux (`open`/`xdg-open` exec directly). On Windows the
/// launcher is `cmd /C start`, which *is* a shell: Rust's argv quoting only
/// quotes args containing space/tab/newline/quote, so cmd metacharacters
/// (`& | < > ( ) ^ % !`) in an attacker-controlled URI would be interpreted
/// as command separators. URIs containing them are refused on Windows.
/// Validation guarantees an allowlisted scheme, so the URI can never look
/// like an option to the opener.
pub fn open_command(uri: &str, platform: Platform) -> Option<Vec<String>> {
    let uri = sanitize_uri(uri)?;
    if platform == Platform::Windows && contains_cmd_metachars(&uri) {
        return None;
    }
    Some(match platform {
        Platform::Macos => vec!["open".to_string(), uri],
        Platform::Linux => vec!["xdg-open".to_string(), uri],
        Platform::Windows => vec![
            "cmd".to_string(),
            "/C".to_string(),
            "start".to_string(),
            String::new(),
            uri,
        ],
    })
}

/// True when `uri` contains characters `cmd.exe` interprets even inside a
/// quoted argv element (command separators, redirection, grouping, delayed
/// / environment-variable expansion). Controls/newlines are already stripped,
/// so only these printable metacharacters are checked.
fn contains_cmd_metachars(uri: &str) -> bool {
    uri.chars()
        .any(|c| matches!(c, '&' | '|' | '<' | '>' | '(' | ')' | '^' | '%' | '!' | '"'))
}

/// True when `ext` (without leading dot) is a dangerous bundle, launcher,
/// installer, or executable extension on `platform`.
pub fn is_bundle_or_launcher_ext(ext: &str, platform: Platform) -> bool {
    let list = match platform {
        Platform::Macos => MACOS_BUNDLE_EXTS,
        Platform::Linux => LINUX_BUNDLE_EXTS,
        Platform::Windows => WINDOWS_BUNDLE_EXTS,
    };
    list.iter().any(|&danger| ext.eq_ignore_ascii_case(danger))
}

fn path_has_dangerous_ext(path: &Path, platform: Platform) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| is_bundle_or_launcher_ext(ext, platform))
}

/// Classify a local target by inspecting both the clicked path and its
/// canonicalized target (catching symlinks to `.app` bundles or executables).
/// Returns `(is_bundle_or_launcher, is_executable_regular_file)`.
fn classify_local_file(
    path: &Path,
    canonical: Option<&Path>,
    meta: &std::fs::Metadata,
    platform: Platform,
) -> (bool, bool) {
    let is_bundle = path_has_dangerous_ext(path, platform)
        || canonical.is_some_and(|c| path_has_dangerous_ext(c, platform));
    #[cfg(unix)]
    let is_exec_file = {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && (meta.permissions().mode() & 0o111) != 0
    };
    #[cfg(not(unix))]
    let is_exec_file = {
        let _ = meta;
        false
    };
    (is_bundle, is_exec_file)
}

/// Validate a local path string before passing it to an OS opener or custom
/// command: must be absolute, non-empty, within [`MAX_URI_CHARS`], free of
/// control bytes, and never a Windows UNC path.
fn validated_local_path(path: &Path, platform: Platform) -> Option<&str> {
    let s = path.to_str()?;
    if s.is_empty() || s.len() > MAX_URI_CHARS || s.chars().any(char::is_control) {
        return None;
    }
    if platform == Platform::Windows {
        if s.starts_with("\\\\") || s.starts_with("//") || !is_windows_drive_path(s) {
            return None;
        }
    } else if !s.starts_with('/') || s.starts_with("//") {
        return None;
    }
    Some(s)
}

/// Action planned for a local file click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAction {
    Open,
    Reveal,
}

/// Argv for safely revealing `path` in the platform file manager instead of
/// executing it.
pub fn reveal_file_command(path: &Path, platform: Platform) -> Option<Vec<String>> {
    let path_str = validated_local_path(path, platform)?;
    Some(match platform {
        Platform::Macos => vec!["open".to_string(), "-R".to_string(), path_str.to_string()],
        Platform::Linux => {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(path);
            let parent_str = validated_local_path(parent, platform)?;
            vec!["xdg-open".to_string(), parent_str.to_string()]
        }
        Platform::Windows => vec!["explorer.exe".to_string(), format!("/select,{path_str}")],
    })
}

/// Argv for opening a safe local path with the platform default opener.
pub fn default_open_file_command(path: &Path, platform: Platform) -> Option<Vec<String>> {
    let path_str = validated_local_path(path, platform)?;
    if platform == Platform::Windows && contains_cmd_metachars(path_str) {
        return None;
    }
    Some(match platform {
        Platform::Macos => vec!["open".to_string(), path_str.to_string()],
        Platform::Linux => vec!["xdg-open".to_string(), path_str.to_string()],
        Platform::Windows => vec![
            "cmd".to_string(),
            "/C".to_string(),
            "start".to_string(),
            String::new(),
            path_str.to_string(),
        ],
    })
}

/// Build argv from a configured `[links] file_opener` template.
///
/// The template is split into argv tokens *first* (using
/// [`crate::pty::split_command_args`], no shell interpolation), and
/// `{path}`, `{line}`, `{col}` are expanded within each argument token
/// afterwards. `argv[0]` is never substituted, and `{path}` is replaced last
/// so filenames containing spaces, quotes, shell metacharacters, or literal
/// `{line}`/`{col}` text can never inject extra arguments or be re-expanded.
pub fn custom_file_opener_command(
    template: &str,
    target: &FileTarget,
    platform: Platform,
) -> Option<Vec<String>> {
    let path_str = validated_local_path(&target.path, platform)?;
    let tokens = crate::pty::split_command_args(template);
    let (program, rest) = tokens.split_first()?;
    if program.is_empty() || program.chars().any(char::is_control) {
        return None;
    }
    let mut argv = Vec::with_capacity(tokens.len() + 1);
    argv.push(program.clone());
    let mut saw_path = false;
    for token in rest {
        if token.contains("{path}") {
            saw_path = true;
        }
        let Some(expanded) = expand_opener_arg(token, path_str, target.line, target.col) else {
            continue;
        };
        argv.push(expanded);
    }
    if !saw_path {
        argv.push(path_str.to_string());
    }
    Some(argv)
}

/// Expand `{path}`, `{line}`, `{col}` inside one already-split argv token.
/// Returns `None` when a standalone optional location arg (`+{line}`,
/// `+{line}:{col}`, `--line={line}`) should be omitted because no line exists.
fn expand_opener_arg(
    token: &str,
    path_str: &str,
    line: Option<u32>,
    col: Option<u32>,
) -> Option<String> {
    if !token.contains("{path}") {
        if token == "+{line}:{col}" {
            let l = line?;
            return Some(match col {
                Some(c) => format!("+{l}:{c}"),
                None => format!("+{l}"),
            });
        }
        if token == "+{line}" {
            return Some(format!("+{}", line?));
        }
        if let Some(prefix) = token.strip_suffix("={line}")
            && !prefix.is_empty()
            && !prefix.contains("{col}")
        {
            return Some(format!("{prefix}={}", line?));
        }
    }
    // Expand `:line:col` / `:line` / `:col` segments first on the template
    // token (before substituting `{path}`, so a filename literally containing
    // `{line}` or `{col}` is never touched).
    let mut s = token.to_string();
    if s.contains(":{line}:{col}") {
        let replacement = match (line, col) {
            (Some(l), Some(c)) => format!(":{l}:{c}"),
            (Some(l), None) => format!(":{l}"),
            (None, _) => String::new(),
        };
        s = s.replace(":{line}:{col}", &replacement);
    }
    if s.contains(":{line}") {
        let replacement = match line {
            Some(l) => format!(":{l}"),
            None => String::new(),
        };
        s = s.replace(":{line}", &replacement);
    }
    if s.contains(":{col}") {
        let replacement = match col {
            Some(c) => format!(":{c}"),
            None => String::new(),
        };
        s = s.replace(":{col}", &replacement);
    }
    if s.contains("{line}") {
        s = s.replace("{line}", &line.unwrap_or(1).to_string());
    }
    if s.contains("{col}") {
        s = s.replace("{col}", &col.unwrap_or(1).to_string());
    }
    if s.contains("{path}") {
        s = s.replace("{path}", path_str);
    }
    Some(s)
}

/// Decide the action (`Open` vs `Reveal`) and argv for opening a local file.
///
/// - Dangerous bundles/launchers (`.app`, `.command`, `.pkg`, `.dmg`,
///   `.desktop`, `.exe`, …) always reveal in the file manager.
/// - With no custom `file_opener`, executable regular files (`+x` on Unix)
///   also reveal in the file manager instead of launching.
/// - With a custom `file_opener`, regular files (including `+x` scripts) and
///   plain directories open in the configured command.
pub fn plan_file_open(
    target: &FileTarget,
    file_opener: &str,
    is_bundle: bool,
    is_exec_file: bool,
    platform: Platform,
) -> Option<(FileAction, Vec<String>)> {
    let custom = !file_opener.trim().is_empty();
    if is_bundle || (!custom && is_exec_file) {
        return reveal_file_command(&target.path, platform).map(|argv| (FileAction::Reveal, argv));
    }
    if custom {
        return custom_file_opener_command(file_opener, target, platform)
            .map(|argv| (FileAction::Open, argv));
    }
    default_open_file_command(&target.path, platform).map(|argv| (FileAction::Open, argv))
}

#[derive(Debug)]
pub enum OpenError {
    /// URI or path failed validation (scheme not allowed / remote host /
    /// local files disabled / empty / oversized).
    Rejected,
    /// Local path does not exist (or is not a regular file / directory).
    NotFound,
    Spawn(std::io::Error),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected => write!(f, "target not allowed"),
            Self::NotFound => write!(f, "file not found"),
            Self::Spawn(e) => write!(f, "{e}"),
        }
    }
}

/// Outcome of opening a [`LinkTarget`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenOutcome {
    /// Opened in the browser, default app, or custom `file_opener`.
    Opened(u32),
    /// Revealed in the platform file manager instead of executing.
    Revealed(u32),
}

/// Spawn `argv` detached with null stdio. When `macos_path_fallback` is true
/// and `argv[0]` is a bare program name missing from launchd's minimal `PATH`,
/// also checks standard macOS user binary directories so `code` / `zed` /
/// `cursor` / `subl` work when launched from `Cometty.app`.
fn spawn_detached(argv: &[String], macos_path_fallback: bool) -> Result<u32, OpenError> {
    let (program, args) = argv.split_first().ok_or(OpenError::Rejected)?;
    let spawn = |prog: &Path| {
        let mut command = std::process::Command::new(prog);
        command
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command.spawn()
    };
    match spawn(Path::new(program)) {
        Ok(child) => Ok(child.id()),
        Err(err)
            if macos_path_fallback
                && cfg!(target_os = "macos")
                && err.kind() == std::io::ErrorKind::NotFound
                && is_bare_program_name(program) =>
        {
            for dir in macos_fallback_bin_dirs() {
                let candidate = dir.join(program);
                if candidate.is_file() {
                    return spawn(&candidate)
                        .map(|child| child.id())
                        .map_err(OpenError::Spawn);
                }
            }
            Err(OpenError::Spawn(err))
        }
        Err(err) => Err(OpenError::Spawn(err)),
    }
}

fn is_bare_program_name(program: &str) -> bool {
    !program.is_empty()
        && !matches!(program, "." | "..")
        && !program.contains('/')
        && !program.contains('\\')
}

fn macos_fallback_bin_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    if let Some(home) = crate::procinfo::home() {
        dirs.push(PathBuf::from(home).join(".local/bin"));
    }
    dirs
}

/// Hand a web `uri` to the platform opener, detached. Returns the spawned pid.
/// Strictly web-only (`http`, `https`, `ftp`, `mailto`).
pub fn open(uri: &str) -> Result<u32, OpenError> {
    let argv = open_command(uri, platform()).ok_or(OpenError::Rejected)?;
    spawn_detached(&argv, false)
}

/// Open a resolved [`LinkTarget`] according to `config` and local-file safety
/// guardrails.
pub fn open_target(target: &LinkTarget, config: &LinksConfig) -> Result<OpenOutcome, OpenError> {
    match target {
        LinkTarget::Url(uri) => open(uri).map(OpenOutcome::Opened),
        LinkTarget::File(file) => open_file(file, config),
    }
}

fn open_file(target: &FileTarget, config: &LinksConfig) -> Result<OpenOutcome, OpenError> {
    if !config.open_files {
        return Err(OpenError::Rejected);
    }
    let meta = std::fs::metadata(&target.path).map_err(|_| OpenError::NotFound)?;
    if !meta.is_file() && !meta.is_dir() {
        return Err(OpenError::Rejected);
    }
    let canonical = std::fs::canonicalize(&target.path).ok();
    let plat = platform();
    let (is_bundle, is_exec_file) =
        classify_local_file(&target.path, canonical.as_deref(), &meta, plat);
    let (action, argv) = plan_file_open(target, &config.file_opener, is_bundle, is_exec_file, plat)
        .ok_or(OpenError::Rejected)?;
    let use_macos_fallback = action == FileAction::Open && !config.file_opener.trim().is_empty();
    let pid = spawn_detached(&argv, use_macos_fallback)?;
    Ok(match action {
        FileAction::Open => OpenOutcome::Opened(pid),
        FileAction::Reveal => OpenOutcome::Revealed(pid),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_requires_allowlisted_scheme() {
        assert_eq!(
            sanitize_uri("  https://x.y  ").as_deref(),
            Some("https://x.y")
        );
        assert!(sanitize_uri("javascript:alert(1)").is_none());
        assert!(sanitize_uri("vscode://file/x").is_none());
        assert!(sanitize_uri("file:///tmp/x").is_none());
        assert!(sanitize_uri("").is_none());
        assert!(sanitize_uri("no-scheme").is_none());
        // Control bytes are stripped, not rejected outright.
        assert_eq!(
            sanitize_uri("https://x\u{7}.y").as_deref(),
            Some("https://x.y")
        );
        // Oversized URIs are refused.
        let huge = format!("https://x.y/{}", "a".repeat(MAX_URI_CHARS));
        assert!(sanitize_uri(&huge).is_none());
    }

    #[test]
    fn open_command_per_platform_stays_web_only() {
        assert_eq!(
            open_command("https://x.y", Platform::Macos).unwrap(),
            vec!["open", "https://x.y"]
        );
        assert_eq!(
            open_command("https://x.y", Platform::Linux).unwrap(),
            vec!["xdg-open", "https://x.y"]
        );
        assert_eq!(
            open_command("https://x.y", Platform::Windows).unwrap(),
            vec!["cmd", "/C", "start", "", "https://x.y"]
        );
        assert!(open_command("javascript:x", Platform::Linux).is_none());
        // The web-only `open_command` (also used by the updater) refuses
        // `file://` on every platform.
        assert!(open_command("file:///tmp/x", Platform::Macos).is_none());
        assert!(open_command("file:///tmp/x", Platform::Linux).is_none());
        assert!(open_command("file:///tmp/x", Platform::Windows).is_none());
    }

    #[test]
    fn windows_refuses_cmd_metachars_others_accept() {
        // `&` would chain a second command under `cmd /C start`.
        assert!(open_command("https://x.y/&calc", Platform::Windows).is_none());
        for evil in [
            "https://x.y/a|b",
            "https://x.y/a>b",
            "https://x.y/a<b",
            "https://x.y/(b)",
            "https://x.y/a^b",
            "https://x.y/%PATH%",
            "https://x.y/a!b",
            "https://x.y/a\"b",
        ] {
            assert!(
                open_command(evil, Platform::Windows).is_none(),
                "{evil} must be refused on Windows"
            );
            // macOS/Linux exec the opener directly (no shell), so the same
            // URI stays openable there.
            assert!(
                open_command(evil, Platform::Macos).is_some(),
                "{evil} must stay openable on macOS"
            );
            assert!(
                open_command(evil, Platform::Linux).is_some(),
                "{evil} must stay openable on Linux"
            );
        }
        // Benign query/fragment characters still pass on Windows.
        assert!(open_command("https://x.y/a?b=c#frag", Platform::Windows).is_some());
        // Fail-closed tradeoff: `&` is legitimate in multi-param queries
        // (`?a=1&b=2`) but indistinguishable from cmd chaining, so such URLs
        // are refused on Windows (copy-paste still works).
        assert!(open_command("https://x.y/a?a=1&b=2", Platform::Windows).is_none());
    }

    #[test]
    fn custom_file_opener_substitutes_safely_and_handles_optional_line_col() {
        let target_full = FileTarget {
            path: PathBuf::from("/Users/me/My Notes {line}.md"),
            line: Some(42),
            col: Some(10),
        };
        let target_line = FileTarget {
            path: PathBuf::from("/work/src/links.rs"),
            line: Some(42),
            col: None,
        };
        let target_plain = FileTarget {
            path: PathBuf::from("/work/src/links.rs"),
            line: None,
            col: None,
        };

        // VS Code / Zed `{path}:{line}:{col}` style.
        assert_eq!(
            custom_file_opener_command(
                "code -g {path}:{line}:{col}",
                &target_full,
                Platform::Macos
            )
            .unwrap(),
            vec!["code", "-g", "/Users/me/My Notes {line}.md:42:10"]
        );
        assert_eq!(
            custom_file_opener_command(
                "code -g {path}:{line}:{col}",
                &target_line,
                Platform::Macos
            )
            .unwrap(),
            vec!["code", "-g", "/work/src/links.rs:42"]
        );
        assert_eq!(
            custom_file_opener_command(
                "code -g {path}:{line}:{col}",
                &target_plain,
                Platform::Macos
            )
            .unwrap(),
            vec!["code", "-g", "/work/src/links.rs"]
        );

        // `+{line}` drops cleanly when no line is present.
        assert_eq!(
            custom_file_opener_command("nvim +{line} {path}", &target_line, Platform::Macos)
                .unwrap(),
            vec!["nvim", "+42", "/work/src/links.rs"]
        );
        assert_eq!(
            custom_file_opener_command("nvim +{line} {path}", &target_plain, Platform::Macos)
                .unwrap(),
            vec!["nvim", "/work/src/links.rs"]
        );

        // Standalone `{line}` defaults to 1 so `--line` never dangles.
        assert_eq!(
            custom_file_opener_command("idea --line {line} {path}", &target_plain, Platform::Macos)
                .unwrap(),
            vec!["idea", "--line", "1", "/work/src/links.rs"]
        );

        // No `{path}` placeholder -> path appended as final argument.
        assert_eq!(
            custom_file_opener_command(
                "open -a \"Visual Studio Code\"",
                &target_plain,
                Platform::Macos
            )
            .unwrap(),
            vec!["open", "-a", "Visual Studio Code", "/work/src/links.rs"]
        );

        // Shell metacharacters / spaces in filename stay inside a single arg.
        let scary = FileTarget {
            path: PathBuf::from("/tmp/a $(touch pwned); rm -rf .txt"),
            line: Some(3),
            col: None,
        };
        let argv =
            custom_file_opener_command("zed {path}:{line}:{col}", &scary, Platform::Macos).unwrap();
        assert_eq!(argv.len(), 2);
        assert_eq!(argv[0], "zed");
        assert_eq!(argv[1], "/tmp/a $(touch pwned); rm -rf .txt:3");
    }

    #[test]
    fn guardrails_plan_reveal_for_executables_and_bundles() {
        let app = FileTarget {
            path: PathBuf::from("/Applications/Calculator.app"),
            line: None,
            col: None,
        };
        let script = FileTarget {
            path: PathBuf::from("/work/scripts/release.sh"),
            line: Some(12),
            col: None,
        };
        let doc = FileTarget {
            path: PathBuf::from("/work/README.md"),
            line: None,
            col: None,
        };

        // Bundles ALWAYS reveal, even with a custom `file_opener`.
        assert_eq!(
            plan_file_open(&app, "", true, false, Platform::Macos),
            Some((
                FileAction::Reveal,
                vec![
                    "open".into(),
                    "-R".into(),
                    "/Applications/Calculator.app".into()
                ]
            ))
        );
        assert_eq!(
            plan_file_open(&app, "code -g {path}", true, false, Platform::Macos),
            Some((
                FileAction::Reveal,
                vec![
                    "open".into(),
                    "-R".into(),
                    "/Applications/Calculator.app".into()
                ]
            ))
        );

        // Executable regular file: reveals under OS default, opens in custom editor.
        assert_eq!(
            plan_file_open(&script, "", false, true, Platform::Macos),
            Some((
                FileAction::Reveal,
                vec![
                    "open".into(),
                    "-R".into(),
                    "/work/scripts/release.sh".into()
                ]
            ))
        );
        assert_eq!(
            plan_file_open(&script, "", false, true, Platform::Linux),
            Some((
                FileAction::Reveal,
                vec!["xdg-open".into(), "/work/scripts".into()]
            ))
        );
        assert_eq!(
            plan_file_open(
                &script,
                "code -g {path}:{line}",
                false,
                true,
                Platform::Macos
            ),
            Some((
                FileAction::Open,
                vec![
                    "code".into(),
                    "-g".into(),
                    "/work/scripts/release.sh:12".into()
                ]
            ))
        );

        // Safe non-executable doc opens directly under OS default.
        assert_eq!(
            plan_file_open(&doc, "", false, false, Platform::Macos),
            Some((
                FileAction::Open,
                vec!["open".into(), "/work/README.md".into()]
            ))
        );
        assert_eq!(
            plan_file_open(&doc, "", false, false, Platform::Linux),
            Some((
                FileAction::Open,
                vec!["xdg-open".into(), "/work/README.md".into()]
            ))
        );

        // Windows: `.js` is dangerous there, safe on macOS/Linux.
        assert!(is_bundle_or_launcher_ext("js", Platform::Windows));
        assert!(!is_bundle_or_launcher_ext("js", Platform::Macos));
        assert!(!is_bundle_or_launcher_ext("js", Platform::Linux));
        let win_exe = FileTarget {
            path: PathBuf::from(r"C:\Users\me\tool.exe"),
            line: None,
            col: None,
        };
        assert_eq!(
            plan_file_open(&win_exe, "", true, false, Platform::Windows),
            Some((
                FileAction::Reveal,
                vec![
                    "explorer.exe".into(),
                    r"/select,C:\Users\me\tool.exe".into()
                ]
            ))
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_to_bundle_or_executable_is_caught_by_canonical_check() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = std::env::temp_dir().join(format!(
            "cometty-links-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        // 1. Symlink `harmless.txt -> Fake.app` (a directory bundle).
        let app_dir = dir.join("Fake.app");
        std::fs::create_dir_all(&app_dir).unwrap();
        let link_to_app = dir.join("harmless.txt");
        symlink(&app_dir, &link_to_app).unwrap();
        let meta = std::fs::metadata(&link_to_app).unwrap();
        let canon = std::fs::canonicalize(&link_to_app).ok();
        let (is_bundle, _) =
            classify_local_file(&link_to_app, canon.as_deref(), &meta, Platform::Macos);
        assert!(
            is_bundle,
            "symlink to .app bundle must trigger bundle guardrail"
        );

        // 2. Symlink `notes.md -> exec_bin` (+x regular file).
        let exec_bin = dir.join("exec_bin");
        std::fs::write(&exec_bin, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&exec_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link_to_exec = dir.join("notes.md");
        symlink(&exec_bin, &link_to_exec).unwrap();
        let meta = std::fs::metadata(&link_to_exec).unwrap();
        let canon = std::fs::canonicalize(&link_to_exec).ok();
        let (_, is_exec) =
            classify_local_file(&link_to_exec, canon.as_deref(), &meta, Platform::Macos);
        assert!(
            is_exec,
            "symlink to +x binary must trigger executable guardrail"
        );

        // 3. Regular non-executable file passes both guardrails.
        let plain = dir.join("plain.txt");
        std::fs::write(&plain, b"hello").unwrap();
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
        let meta = std::fs::metadata(&plain).unwrap();
        let canon = std::fs::canonicalize(&plain).ok();
        let (is_bundle, is_exec) =
            classify_local_file(&plain, canon.as_deref(), &meta, Platform::Macos);
        assert!(!is_bundle && !is_exec);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
