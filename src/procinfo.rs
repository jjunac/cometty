//! Foreground-process introspection for `$command` / `$cwd` tab labels and
//! tab hover-card resource usage.
//!
//! Best-effort only: every function returns `None` when the platform or the
//! process state makes the answer unavailable (other-user processes, a pid
//! that just exited, Windows), and callers then fall back to shell-reported
//! data (OSC 7), cached command basenames, or empty fields. `$cwd` queries
//! target the shell's pid (see [`crate::pty::PtySession::shell_pid`]), not the
//! foreground job, so a job's transient `chdir`s never move the label.
//!
//! Label facts refresh after tab output (`Tab::refresh_title`); process-tree
//! CPU/RAM and full command lines are queried only while a tab is hovered
//! (`app::tab_hover`), never on paint and never at idle.

/// Upper bound on PIDs walked for one tab's process tree, so a fork storm
/// cannot stall the UI thread while sampling a hovered tab.
pub const MAX_TREE_PIDS: usize = 256;

/// Upper bound on formatted command-line characters returned for hover tooltips.
pub const MAX_CMDLINE_CHARS: usize = 256;

/// Upper bound on raw `KERN_PROCARGS2` / `/proc/<pid>/cmdline` bytes copied.
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
const MAX_PROCARGS_BYTES: usize = 256 * 1024;

/// Point-in-time resource snapshot of a tab's live process tree (the shell,
/// its descendants, and any foreground process-group members).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessTreeSample {
    /// Cumulative CPU time (user + system, including reaped children) across
    /// all sampled processes, in nanoseconds. Diff two samples to obtain CPU %.
    pub cpu_ns: u64,
    /// Total physical memory footprint (macOS `ri_phys_footprint`, Linux RSS)
    /// across all live sampled processes, in bytes.
    pub ram_bytes: u64,
    /// Number of live processes included in the sample.
    pub process_count: usize,
    /// True when the tree walk hit [`MAX_TREE_PIDS`] and stopped early.
    pub truncated: bool,
}

/// `$HOME` (or `%USERPROFILE%` on Windows) with any trailing slash removed,
/// when set and non-empty.
pub fn home() -> Option<String> {
    let home = std::env::var("HOME").ok().or_else(|| {
        if cfg!(target_os = "windows") {
            std::env::var("USERPROFILE").ok()
        } else {
            None
        }
    })?;
    let trimmed = home.trim_end_matches(['/', '\\']);
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Local machine hostname (best-effort), used to tell local `file://` URLs
/// and `OSC 7` reports apart from remote hosts.
pub fn hostname() -> Option<String> {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: `buf` is a live writable buffer of `buf.len()` bytes.
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
        if rc != 0 {
            return None;
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let name = std::str::from_utf8(&buf[..end]).ok()?.trim();
        (!name.is_empty()).then(|| name.to_string())
    }
    #[cfg(windows)]
    {
        let name = std::env::var("COMPUTERNAME").ok()?;
        let trimmed = name.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// Rewrite a leading `$HOME` (or the whole path) to `~`.
/// Paths that merely share the prefix (`/Users/xavier` vs `/Users/x`) and
/// paths without a `$HOME` are returned unchanged.
pub fn shorten_home(path: &str) -> String {
    shorten_home_with(path, home().as_deref())
}

/// [`shorten_home`] with an explicit home (testable seam).
fn shorten_home_with(path: &str, home: Option<&str>) -> String {
    let Some(home) = home else {
        return path.to_string();
    };
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return path.to_string();
    }
    if path == home {
        return "~".to_string();
    }
    match path.strip_prefix(home) {
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// Executable basename of `pid` (`nvim`, `cargo`, `zsh`, …).
pub fn command(pid: i32) -> Option<String> {
    platform::command(pid, false)
}

/// Exact executable basename for close-confirmation exclusions.
pub fn executable_basename(pid: i32) -> Option<String> {
    platform::command(pid, true)
}

/// Full command line of `pid` (`cargo test --locked`, `zsh -l`, …), with
/// `argv[0]` shortened to its basename, control characters collapsed, and the
/// result capped at [`MAX_CMDLINE_CHARS`].
pub fn command_line(pid: i32) -> Option<String> {
    if pid <= 0 {
        return None;
    }
    platform::command_line(pid)
}

/// Resource snapshot of one tab's live process tree: all descendants of
/// `shell_pid` plus any members of `fg_pgid` (deduplicated, capped at
/// [`MAX_TREE_PIDS`]). Returns `None` when no live process can be read.
pub fn process_tree_stats(
    shell_pid: Option<i32>,
    fg_pgid: Option<i32>,
) -> Option<ProcessTreeSample> {
    platform::process_tree_stats(shell_pid, fg_pgid)
}

/// Absolute working directory of `pid`.
pub fn cwd(pid: i32) -> Option<String> {
    platform::cwd(pid)
}

/// Name of an executable path, ignoring a Linux ` (deleted)` suffix.
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
fn exe_name(path: &str) -> Option<String> {
    let path = path.strip_suffix(" (deleted)").unwrap_or(path);
    let name = path.rsplit('/').next()?.trim();
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn exact_exe_name(path: &str) -> Option<String> {
    let name = path.rsplit('/').next()?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// Normalize `argv[0]` into a clean display program name (basename, dropping
/// a login-shell leading `-` such as `-zsh`).
fn argv0_display(arg0: &str) -> Option<String> {
    let trimmed = arg0.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = if !trimmed.contains('/') {
        trimmed.strip_prefix('-').unwrap_or(trimmed)
    } else {
        trimmed
    };
    exe_name(stripped).or_else(|| {
        let fallback = stripped.trim();
        (!fallback.is_empty()).then(|| fallback.to_string())
    })
}

/// Format an `argv` slice for a hover tooltip: basename of `argv[0]` followed
/// by sanitized arguments, collapsing control characters/whitespace runs and
/// capping at [`MAX_CMDLINE_CHARS`].
fn format_cmdline<S: AsRef<str>>(args: &[S]) -> Option<String> {
    let first = args.first()?.as_ref();
    let program = argv0_display(first)?;
    let mut out = String::new();
    let mut chars = 0usize;
    let mut truncated = false;
    let push_clean = |token: &str, out: &mut String, chars: &mut usize, truncated: &mut bool| {
        let mut pending_space = !out.is_empty();
        for ch in token.chars() {
            let normalized = if ch.is_whitespace() || ch.is_control() {
                if ch.is_whitespace() || matches!(ch, '\n' | '\r' | '\t') {
                    ' '
                } else {
                    continue;
                }
            } else {
                ch
            };
            if normalized == ' ' {
                if !out.is_empty() {
                    pending_space = true;
                }
                continue;
            }
            if pending_space {
                if *chars >= MAX_CMDLINE_CHARS {
                    *truncated = true;
                    return;
                }
                out.push(' ');
                *chars += 1;
                pending_space = false;
            }
            if *chars >= MAX_CMDLINE_CHARS {
                *truncated = true;
                return;
            }
            out.push(normalized);
            *chars += 1;
        }
    };
    push_clean(&program, &mut out, &mut chars, &mut truncated);
    for arg in &args[1..] {
        if truncated {
            break;
        }
        let s = arg.as_ref();
        if s.trim().is_empty() {
            continue;
        }
        push_clean(s, &mut out, &mut chars, &mut truncated);
    }
    if out.is_empty() {
        return None;
    }
    if truncated {
        out.pop();
        while out.ends_with(' ') {
            out.pop();
        }
        out.push('…');
    }
    Some(out)
}

/// Parse macOS `KERN_PROCARGS2` raw buffer: `[argc: i32][exec_path\0][\0...][argv[0]\0...]`.
/// Reads at most `argc` arguments and never touches the trailing `environ` block.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_procargs2(raw: &[u8]) -> Option<String> {
    if raw.len() < 4 {
        return None;
    }
    let argc = i32::from_ne_bytes([raw[0], raw[1], raw[2], raw[3]]);
    if argc <= 0 {
        return None;
    }
    let mut pos = 4;
    // Skip kernel exec_path up to its terminating NUL.
    let nul = raw[pos..].iter().position(|&b| b == 0)?;
    pos += nul;
    // Skip alignment NUL padding between exec_path and argv[0].
    while pos < raw.len() && raw[pos] == 0 {
        pos += 1;
    }
    // Cap parsed arguments; `format_cmdline` truncates at MAX_CMDLINE_CHARS anyway.
    let limit = (argc as usize).min(128);
    let mut args = Vec::with_capacity(limit.min(16));
    for _ in 0..limit {
        if pos >= raw.len() {
            break;
        }
        let end = raw[pos..]
            .iter()
            .position(|&b| b == 0)
            .map_or(raw.len(), |off| pos + off);
        args.push(String::from_utf8_lossy(&raw[pos..end]).into_owned());
        pos = end.saturating_add(1);
    }
    format_cmdline(&args)
}

/// Parse Linux `/proc/<pid>/cmdline` (NUL-separated `argv`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_linux_cmdline(raw: &[u8]) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let mut end = raw.len();
    while end > 0 && raw[end - 1] == 0 {
        end -= 1;
    }
    if end == 0 {
        return None;
    }
    let args: Vec<String> = raw[..end]
        .split(|&b| b == 0)
        .take(128)
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    format_cmdline(&args)
}

/// Parse Linux `/proc/<pid>/stat` into `(total_cpu_ticks, rss_pages)`.
/// Splits past the *last* `')'` so process names containing spaces or
/// parentheses (`(Web Content)`) are handled safely.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_linux_stat(stat: &str) -> Option<(u64, u64)> {
    let (_, rest) = stat.rsplit_once(')')?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // After ')': index 0 is field 3 (state); utime=14, stime=15, cutime=16,
    // cstime=17, rss=24 -> indices 11, 12, 13, 14, 21.
    if fields.len() <= 21 {
        return None;
    }
    let utime = fields[11].parse::<u64>().ok()?;
    let stime = fields[12].parse::<u64>().ok()?;
    let cutime = fields[13].parse::<i64>().ok()?.max(0) as u64;
    let cstime = fields[14].parse::<i64>().ok()?.max(0) as u64;
    let rss_pages = fields[21].parse::<i64>().ok()?.max(0) as u64;
    let ticks = utime
        .saturating_add(stime)
        .saturating_add(cutime)
        .saturating_add(cstime);
    Some((ticks, rss_pages))
}

/// Convert Mach absolute time ticks to nanoseconds using `u128` intermediates.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn abs_to_ns(ticks: u64, numer: u64, denom: u64) -> u64 {
    if denom == 0 {
        return ticks;
    }
    ((u128::from(ticks) * u128::from(numer)) / u128::from(denom)).min(u128::from(u64::MAX)) as u64
}

/// Convert Linux clock ticks (`_SC_CLK_TCK`) to nanoseconds using `u128` intermediates.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn ticks_to_ns(ticks: u64, clk_tck: u64) -> u64 {
    if clk_tck == 0 {
        return 0;
    }
    ((u128::from(ticks) * 1_000_000_000u128) / u128::from(clk_tck)).min(u128::from(u64::MAX)) as u64
}

#[cfg(target_os = "macos")]
mod platform {
    use std::collections::{HashSet, VecDeque};
    use std::sync::OnceLock;

    use super::{MAX_PROCARGS_BYTES, MAX_TREE_PIDS, ProcessTreeSample};

    /// `MAXPATHLEN` bytes in the flattened `vip_path` buffer.
    const PATH_CAP: usize = 1024;

    #[repr(C)]
    struct MachTimebaseInfo {
        numer: u32,
        denom: u32,
    }

    unsafe extern "C" {
        fn mach_timebase_info(info: *mut MachTimebaseInfo) -> libc::c_int;
    }

    fn mach_timebase() -> (u64, u64) {
        static TIMEBASE: OnceLock<(u64, u64)> = OnceLock::new();
        *TIMEBASE.get_or_init(|| {
            let mut tb = MachTimebaseInfo { numer: 1, denom: 1 };
            // SAFETY: `tb` is a live writable `mach_timebase_info_data_t`.
            let rc = unsafe { mach_timebase_info(&raw mut tb) };
            if rc == 0 && tb.numer > 0 && tb.denom > 0 {
                (u64::from(tb.numer), u64::from(tb.denom))
            } else {
                (1, 1)
            }
        })
    }

    pub fn command(pid: i32, exact: bool) -> Option<String> {
        let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: `buf` is a live buffer of exactly `buffersize` bytes.
        let len = unsafe {
            libc::proc_pidpath(
                pid,
                buf.as_mut_ptr().cast(),
                libc::PROC_PIDPATHINFO_MAXSIZE as u32,
            )
        };
        if len <= 0 {
            return None;
        }
        let path = std::str::from_utf8(&buf[..len as usize]).ok()?;
        if exact {
            super::exact_exe_name(path)
        } else {
            super::exe_name(path)
        }
    }

    pub fn command_line(pid: i32) -> Option<String> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut size: libc::size_t = 0;
        // SAFETY: valid 3-element sysctl MIB querying required byte size.
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                std::ptr::null_mut(),
                &raw mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 || !(4..=MAX_PROCARGS_BYTES).contains(&size) {
            return None;
        }
        let cap = size.saturating_add(4096).min(MAX_PROCARGS_BYTES);
        let mut buf = vec![0u8; cap];
        let mut actual = cap;
        // SAFETY: `buf` is a live writable buffer of `actual` bytes.
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                buf.as_mut_ptr().cast(),
                &raw mut actual,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 || actual < 4 {
            return None;
        }
        buf.truncate(actual);
        super::parse_procargs2(&buf)
    }

    /// Query direct children (`pgrp = false`) or process-group members (`pgrp = true`).
    /// Both `proc_listchildpids` and `proc_listpgrppids` return the PID count written.
    fn list_related_pids(id: i32, pgrp: bool) -> Vec<i32> {
        if id <= 0 {
            return Vec::new();
        }
        let mut stack = [0i32; 64];
        let call = |buf: &mut [i32]| -> usize {
            let Ok(bytes) = libc::c_int::try_from(std::mem::size_of_val(buf)) else {
                return 0;
            };
            // SAFETY: `buf` is a live writable slice of `bytes` bytes.
            let count = unsafe {
                if pgrp {
                    libc::proc_listpgrppids(id, buf.as_mut_ptr().cast(), bytes)
                } else {
                    libc::proc_listchildpids(id, buf.as_mut_ptr().cast(), bytes)
                }
            };
            usize::try_from(count).unwrap_or(0).min(buf.len())
        };
        let n = call(&mut stack);
        if n < stack.len() {
            return stack[..n].iter().copied().filter(|&p| p > 0).collect();
        }
        let mut wide = vec![0i32; MAX_TREE_PIDS];
        let n = call(&mut wide);
        wide.truncate(n);
        wide.retain(|&p| p > 0);
        wide
    }

    pub fn process_tree_stats(
        shell_pid: Option<i32>,
        fg_pgid: Option<i32>,
    ) -> Option<ProcessTreeSample> {
        let mut queue = VecDeque::new();
        let mut seen = HashSet::new();
        let mut truncated = false;
        let enqueue =
            |pid: i32, queue: &mut VecDeque<i32>, seen: &mut HashSet<i32>, truncated: &mut bool| {
                if pid <= 0 || seen.contains(&pid) {
                    return;
                }
                if seen.len() >= MAX_TREE_PIDS {
                    *truncated = true;
                    return;
                }
                seen.insert(pid);
                queue.push_back(pid);
            };
        if let Some(pid) = shell_pid {
            enqueue(pid, &mut queue, &mut seen, &mut truncated);
        }
        if let Some(pgid) = fg_pgid {
            enqueue(pgid, &mut queue, &mut seen, &mut truncated);
            for pid in list_related_pids(pgid, true) {
                enqueue(pid, &mut queue, &mut seen, &mut truncated);
            }
        }
        if queue.is_empty() {
            return None;
        }
        let (numer, denom) = mach_timebase();
        let mut total_cpu_ns: u64 = 0;
        let mut total_ram: u64 = 0;
        let mut count: usize = 0;
        while let Some(pid) = queue.pop_front() {
            // SAFETY: an all-zero `rusage_info_v4` is a valid out-parameter.
            let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
            // SAFETY: flavor matches `rusage_info_v4`, live for the call.
            let rc = unsafe {
                libc::proc_pid_rusage(
                    pid,
                    libc::RUSAGE_INFO_V4,
                    (&raw mut info).cast::<libc::rusage_info_t>(),
                )
            };
            if rc == 0 {
                let ticks = info
                    .ri_user_time
                    .saturating_add(info.ri_system_time)
                    .saturating_add(info.ri_child_user_time)
                    .saturating_add(info.ri_child_system_time);
                total_cpu_ns = total_cpu_ns.saturating_add(super::abs_to_ns(ticks, numer, denom));
                let ram = if info.ri_phys_footprint > 0 {
                    info.ri_phys_footprint
                } else {
                    info.ri_resident_size
                };
                total_ram = total_ram.saturating_add(ram);
                count += 1;
            }
            if !truncated {
                for child in list_related_pids(pid, false) {
                    enqueue(child, &mut queue, &mut seen, &mut truncated);
                }
            }
        }
        (count > 0).then_some(ProcessTreeSample {
            cpu_ns: total_cpu_ns,
            ram_bytes: total_ram,
            process_count: count,
            truncated,
        })
    }

    pub fn cwd(pid: i32) -> Option<String> {
        // SAFETY: an all-zero `proc_vnodepathinfo` is a valid initial value.
        let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as i32;
        // SAFETY: `info` is a live buffer of `size` bytes for this flavor.
        let written = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDVNODEPATHINFO,
                0,
                (&raw mut info).cast(),
                size,
            )
        };
        if written != size {
            return None;
        }
        // `vip_path` is `[[c_char; 32]; 32]`; read the flat MAXPATHLEN bytes
        // bounded instead of trusting a NUL terminator.
        // SAFETY: the field is `PATH_CAP` contiguous `c_char`s.
        let bytes = unsafe {
            std::slice::from_raw_parts(info.pvi_cdir.vip_path.as_ptr().cast::<u8>(), PATH_CAP)
        };
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(PATH_CAP);
        let path = String::from_utf8_lossy(&bytes[..end]).trim().to_string();
        (!path.is_empty()).then_some(path)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::collections::{HashSet, VecDeque};
    use std::io::Read;
    use std::sync::OnceLock;

    use super::{MAX_PROCARGS_BYTES, MAX_TREE_PIDS, ProcessTreeSample};

    fn clk_tck() -> u64 {
        static TCK: OnceLock<u64> = OnceLock::new();
        *TCK.get_or_init(|| {
            // SAFETY: `sysconf(_SC_CLK_TCK)` has no preconditions.
            let val = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
            u64::try_from(val).ok().filter(|&v| v > 0).unwrap_or(100)
        })
    }

    fn page_size() -> u64 {
        static PAGE: OnceLock<u64> = OnceLock::new();
        *PAGE.get_or_init(|| {
            // SAFETY: `sysconf(_SC_PAGESIZE)` has no preconditions.
            let val = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
            u64::try_from(val).ok().filter(|&v| v > 0).unwrap_or(4096)
        })
    }

    pub fn command(pid: i32, exact: bool) -> Option<String> {
        let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
        if exact {
            let path = exe.to_str()?;
            // The kernel appends this suffix to deleted paths; the exact name
            // is ambiguous when the suffix itself could be part of the name.
            if path.ends_with(" (deleted)") {
                return None;
            }
            super::exact_exe_name(path)
        } else {
            super::exe_name(&exe.to_string_lossy())
        }
    }

    pub fn command_line(pid: i32) -> Option<String> {
        let file = std::fs::File::open(format!("/proc/{pid}/cmdline")).ok()?;
        let mut buf = Vec::new();
        file.take(MAX_PROCARGS_BYTES.min(64 * 1024) as u64)
            .read_to_end(&mut buf)
            .ok()?;
        super::parse_linux_cmdline(&buf)
    }

    fn child_pids(pid: i32) -> Vec<i32> {
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
            return Vec::new();
        };
        let mut children = Vec::new();
        for entry in tasks.flatten() {
            let path = entry.path().join("children");
            if let Ok(text) = std::fs::read_to_string(path) {
                for tok in text.split_whitespace() {
                    if let Ok(child) = tok.parse::<i32>()
                        && child > 0
                    {
                        children.push(child);
                    }
                }
            }
        }
        children
    }

    pub fn process_tree_stats(
        shell_pid: Option<i32>,
        fg_pgid: Option<i32>,
    ) -> Option<ProcessTreeSample> {
        let mut queue = VecDeque::new();
        let mut seen = HashSet::new();
        let mut truncated = false;
        let enqueue =
            |pid: i32, queue: &mut VecDeque<i32>, seen: &mut HashSet<i32>, truncated: &mut bool| {
                if pid <= 0 || seen.contains(&pid) {
                    return;
                }
                if seen.len() >= MAX_TREE_PIDS {
                    *truncated = true;
                    return;
                }
                seen.insert(pid);
                queue.push_back(pid);
            };
        if let Some(pid) = shell_pid {
            enqueue(pid, &mut queue, &mut seen, &mut truncated);
        }
        if let Some(pgid) = fg_pgid {
            enqueue(pgid, &mut queue, &mut seen, &mut truncated);
        }
        if queue.is_empty() {
            return None;
        }
        let tck = clk_tck();
        let page = page_size();
        let mut total_cpu_ns: u64 = 0;
        let mut total_ram: u64 = 0;
        let mut count: usize = 0;
        while let Some(pid) = queue.pop_front() {
            if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
                && let Some((ticks, rss_pages)) = super::parse_linux_stat(&stat)
            {
                total_cpu_ns = total_cpu_ns.saturating_add(super::ticks_to_ns(ticks, tck));
                total_ram = total_ram.saturating_add(rss_pages.saturating_mul(page));
                count += 1;
            }
            if !truncated {
                for child in child_pids(pid) {
                    enqueue(child, &mut queue, &mut seen, &mut truncated);
                }
            }
        }
        (count > 0).then_some(ProcessTreeSample {
            cpu_ns: total_cpu_ns,
            ram_bytes: total_ram,
            process_count: count,
            truncated,
        })
    }

    pub fn cwd(pid: i32) -> Option<String> {
        let cwd = std::fs::read_link(format!("/proc/{pid}/cwd")).ok()?;
        let path = cwd.to_string_lossy().trim().to_string();
        (!path.is_empty()).then_some(path)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    use super::ProcessTreeSample;

    pub fn command(_pid: i32, _exact: bool) -> Option<String> {
        None
    }

    pub fn command_line(_pid: i32) -> Option<String> {
        None
    }

    pub fn process_tree_stats(
        _shell_pid: Option<i32>,
        _fg_pgid: Option<i32>,
    ) -> Option<ProcessTreeSample> {
        None
    }

    pub fn cwd(_pid: i32) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_home_prefix_only() {
        assert_eq!(shorten_home_with("/Users/x/dev", Some("/Users/x")), "~/dev");
        assert_eq!(shorten_home_with("/Users/x", Some("/Users/x")), "~");
        assert_eq!(shorten_home_with("/Users/x/", Some("/Users/x/")), "~/");
        // Prefix that isn't a path boundary is untouched.
        assert_eq!(
            shorten_home_with("/Users/xavier/dev", Some("/Users/x")),
            "/Users/xavier/dev"
        );
        assert_eq!(shorten_home_with("/tmp/x", Some("/Users/x")), "/tmp/x");
        assert_eq!(shorten_home_with("/tmp/x", None), "/tmp/x");
        assert_eq!(shorten_home_with("/tmp/x", Some("")), "/tmp/x");
    }

    #[test]
    fn exe_name_takes_basename() {
        assert_eq!(exe_name("/usr/bin/python3"), Some("python3".to_string()));
        assert_eq!(exe_name("/usr/bin/foo (deleted)"), Some("foo".to_string()));
        assert_eq!(exe_name("zsh"), Some("zsh".to_string()));
        assert_eq!(exe_name("/usr/bin/"), None);
        assert_eq!(exe_name(""), None);
        assert_eq!(exact_exe_name("/usr/bin/ssh "), Some("ssh ".to_owned()));
    }

    #[test]
    fn format_cmdline_normalizes_argv0_sanitizes_controls_and_caps_length() {
        assert_eq!(
            format_cmdline(&["/opt/homebrew/bin/cargo", "test", "--locked"]),
            Some("cargo test --locked".to_string())
        );
        // Login shell leading '-' is stripped cleanly.
        assert_eq!(format_cmdline(&["-zsh"]), Some("zsh".to_string()));
        // Embedded newlines/tabs/control chars collapse cleanly.
        assert_eq!(
            format_cmdline(&["/usr/bin/python3", "-c", "import os\n\tprint(1)\x07"]),
            Some("python3 -c import os print(1)".to_string())
        );
        // Empty input produces None.
        assert_eq!(format_cmdline::<&str>(&[]), None);
        assert_eq!(format_cmdline(&["   "]), None);
        // Very long argument lists truncate cleanly with an ellipsis.
        let long = "a".repeat(MAX_CMDLINE_CHARS + 50);
        let formatted = format_cmdline(&["cmd", &long]).unwrap();
        assert!(formatted.ends_with('…'));
        assert!(formatted.chars().count() <= MAX_CMDLINE_CHARS);
    }

    #[test]
    fn parse_procargs2_extracts_argc_only_and_ignores_environ() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&3i32.to_ne_bytes());
        buf.extend_from_slice(b"/usr/local/bin/cargo\0\0\0");
        buf.extend_from_slice(b"/usr/local/bin/cargo\0test\0--locked\0SECRET_TOKEN=nope\0");
        assert_eq!(
            parse_procargs2(&buf),
            Some("cargo test --locked".to_string())
        );
        assert_eq!(parse_procargs2(&[]), None);
        assert_eq!(parse_procargs2(&0i32.to_ne_bytes()), None);
        assert_eq!(parse_procargs2(&(-1i32).to_ne_bytes()), None);
    }

    #[test]
    fn parse_linux_cmdline_and_stat_handle_spaces_and_parens() {
        assert_eq!(
            parse_linux_cmdline(b"/usr/bin/nvim\0src/main.rs\0"),
            Some("nvim src/main.rs".to_string())
        );
        assert_eq!(parse_linux_cmdline(b""), None);
        assert_eq!(parse_linux_cmdline(b"\0\0"), None);

        // Process comm with spaces and nested parens: split at the *last* ')'.
        // Fields after ')': 3=S ... 14=utime(100) 15=stime(50) 16=cutime(20) 17=cstime(10) ... 24=rss(256)
        let stat = "1234 (Web (Content) Proc) S 1 1234 1234 0 -1 4194304 0 0 0 0 100 50 20 10 20 0 4 0 999 100000 256 18446744073709551615";
        assert_eq!(parse_linux_stat(stat), Some((180, 256)));
        assert_eq!(ticks_to_ns(180, 100), 1_800_000_000);
        assert_eq!(abs_to_ns(24_000_000, 125, 3), 1_000_000_000);
        assert_eq!(parse_linux_stat("1234 (short) S 1 2"), None);
    }

    #[test]
    fn self_pid_is_introspectable() {
        let pid = std::process::id() as i32;
        let command = command(pid).expect("own executable name");
        assert!(!command.is_empty());
        let cmdline = command_line(pid).expect("own command line");
        assert!(!cmdline.is_empty());
        let cwd = cwd(pid).expect("own working directory");
        assert_eq!(
            std::fs::canonicalize(&cwd).ok(),
            std::fs::canonicalize(std::env::current_dir().unwrap()).ok()
        );
        let stats = process_tree_stats(Some(pid), Some(pid)).expect("own process tree stats");
        assert!(stats.process_count >= 1);
        assert!(stats.ram_bytes > 0);
    }

    #[cfg(unix)]
    #[test]
    fn process_tree_includes_live_child_processes() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .expect("spawn sleep");
        let child_pid = child.id() as i32;
        let self_pid = std::process::id() as i32;
        let stats = process_tree_stats(Some(self_pid), None).expect("self + child stats");
        let child_cmd = command_line(child_pid);
        let _ = child.kill();
        let _ = child.wait();
        assert!(
            stats.process_count >= 2,
            "expected self + child in process tree, got {}",
            stats.process_count
        );
        assert_eq!(child_cmd.as_deref(), Some("sleep 5"));
    }

    #[test]
    fn missing_pid_returns_none() {
        // Pids are positive; a negative one is never valid.
        assert_eq!(command(-1), None);
        assert_eq!(command_line(-1), None);
        assert_eq!(process_tree_stats(Some(-1), None), None);
        assert_eq!(process_tree_stats(None, None), None);
        assert_eq!(cwd(-1), None);
    }

    #[test]
    fn hostname_is_available_on_unix() {
        #[cfg(unix)]
        {
            let name = hostname().expect("local hostname");
            assert!(!name.is_empty());
        }
    }
}
