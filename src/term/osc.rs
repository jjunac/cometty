use base64::Engine as _;

use super::{ClipboardOp, CwdHost, MAX_CLIPBOARD_BYTES, MAX_CWD_HOST_BYTES, Terminal};

/// OSC numbers that set the terminal's window/icon title (`OSC 0/1/2`).
const TITLE_OSC: [&[u8]; 3] = [b"0", b"1", b"2"];
/// Every OSC number cometty acts on; the rest are marked unhandled in logs.
const HANDLED_OSC: [&[u8]; 10] = [
    b"0", b"1", b"2", b"7", b"8", b"9", b"52", b"133", b"777", b"7501",
];
/// Payload characters shown in an OSC debug line before truncating: OSC 52
/// base64 blobs and OSC 8 URLs can be kilobytes long.
const OSC_SUMMARY_CHARS: usize = 120;

/// Borrow the OSC number and split payload. Handlers stream the fragments;
/// ignored sequences never materialize their payload. Preserve
/// the distinction between a bare number and an explicitly empty payload.
struct Osc<'a> {
    number: &'a [u8],
    payload: Option<OscPayload<'a>>,
}

#[derive(Clone, Copy)]
struct OscPayload<'a> {
    first: &'a [u8],
    rest: &'a [&'a [u8]],
}

impl<'a> Osc<'a> {
    fn parse(params: &'a [&'a [u8]]) -> Option<Self> {
        let (number, payload) = match params {
            [] => return None,
            [single] => match single.iter().position(|&b| b == b';') {
                Some(i) => (
                    &single[..i],
                    Some(OscPayload {
                        first: &single[i + 1..],
                        rest: &[],
                    }),
                ),
                None => (*single, None),
            },
            [number, first, rest @ ..] => (*number, Some(OscPayload { first, rest })),
        };
        Some(Self { number, payload })
    }
}

impl<'a> OscPayload<'a> {
    fn bytes(&self) -> impl Iterator<Item = u8> + '_ {
        self.first.iter().copied().chain(
            self.rest
                .iter()
                .flat_map(|piece| std::iter::once(b';').chain(piece.iter().copied())),
        )
    }

    fn len(&self) -> usize {
        self.rest
            .iter()
            .fold(self.first.len(), |len, piece| len + 1 + piece.len())
    }

    /// Split at the first payload separator without joining large fragments.
    fn split_once(self) -> Option<(&'a [u8], Self)> {
        if let Some(i) = self.first.iter().position(|&b| b == b';') {
            return Some((
                &self.first[..i],
                Self {
                    first: &self.first[i + 1..],
                    rest: self.rest,
                },
            ));
        }
        let (first, rest) = self.rest.split_first()?;
        Some((self.first, Self { first, rest }))
    }

    /// Stream `;`-separated fields across borrowed fragments without copying.
    fn fields(self) -> impl Iterator<Item = &'a [u8]> {
        std::iter::once(self.first)
            .chain(self.rest.iter().copied())
            .flat_map(|piece| piece.split(|&b| b == b';'))
    }

    fn chars(&self) -> impl Iterator<Item = char> + '_ {
        // Fragments have an ASCII ';' between them, so no valid UTF-8 scalar
        // crosses a fragment boundary. Lossy decoding each piece is equivalent
        // to decoding the joined bytes, without allocating that joined text.
        lossy_chars(self.first).chain(
            self.rest
                .iter()
                .flat_map(|piece| std::iter::once(';').chain(lossy_chars(piece))),
        )
    }
}

fn lossy_chars(bytes: &[u8]) -> impl Iterator<Item = char> + '_ {
    bytes.utf8_chunks().flat_map(|chunk| {
        chunk
            .valid()
            .chars()
            .chain((!chunk.invalid().is_empty()).then_some('\u{fffd}'))
    })
}

/// Extract an `OSC 0/1/2` window-title update from vte's split params.
///
/// Embedded control characters (newline, BEL, ESC, …) are stripped: titles
/// flow into the tab bar and the OS window title, where controls could break
/// layout or smuggle sequences.
fn title_payload(payload: OscPayload<'_>, max_chars: usize) -> String {
    let mut chars = payload
        .chars()
        .filter(|c| !c.is_control())
        .skip_while(|c| c.is_whitespace());
    let mut title: String = chars.by_ref().take(max_chars.max(1)).collect();
    // Trim *before* truncation, as before. A whitespace suffix of our prefix
    // stays if a non-space occurs later in the original title; otherwise it
    // really was trailing whitespace and should be removed.
    if title.ends_with(char::is_whitespace) && !chars.any(|c| !c.is_whitespace()) {
        title.truncate(title.trim_end().len());
    }
    title
}

/// Extract an `OSC 7` working-directory update (`file://host/path`), returning
/// its bounded authority host alongside the decoded path.
///
/// Non-`file` schemes and relative paths are rejected. Authorities longer than
/// [`MAX_CWD_HOST_BYTES`] (or containing control chars) are recorded as
/// [`CwdHost::Oversized`] without copying the excess bytes.
fn cwd_payload_with_host(payload: OscPayload<'_>, max_chars: usize) -> Option<(CwdHost, String)> {
    let mut chars = payload.chars();
    if !chars.by_ref().take(7).eq("file://".chars()) {
        return None;
    }
    let mut host_buf = String::new();
    let mut oversized = false;
    let mut found_slash = false;
    for c in chars.by_ref() {
        if c == '/' {
            found_slash = true;
            break;
        }
        if !oversized {
            if c.is_control() || host_buf.len() + c.len_utf8() > MAX_CWD_HOST_BYTES {
                oversized = true;
                host_buf.clear();
            } else {
                host_buf.push(c);
            }
        }
    }
    if !found_slash {
        return None;
    }
    let host = if oversized {
        CwdHost::Oversized
    } else if host_buf.is_empty() {
        CwdHost::Empty
    } else {
        CwdHost::Named(host_buf)
    };
    let path_bytes = std::iter::once('/').chain(chars).flat_map(|c| {
        let mut bytes = [0; 4];
        let len = c.encode_utf8(&mut bytes).len();
        bytes.into_iter().take(len)
    });
    let max_chars = max_chars.max(1);
    // Four decoded bytes per retained scalar suffice, even with invalid UTF-8.
    // Never decode/copy a megabyte-long suffix to keep a 256-character label.
    let decoded: Vec<u8> = percent_decoded(path_bytes)
        .take(max_chars.saturating_mul(4))
        .collect();
    let path = String::from_utf8_lossy(&decoded)
        .chars()
        .take(max_chars)
        .collect();
    Some((host, path))
}

/// Extract an `OSC 7` working-directory path (`file://host/path`).
#[cfg(test)]
fn cwd_payload(payload: OscPayload<'_>, max_chars: usize) -> Option<String> {
    cwd_payload_with_host(payload, max_chars).map(|(_, path)| path)
}

/// Decode `%XX` escapes (paths with spaces, non-UTF-8 bytes, …). Invalid
/// escapes are kept literally.
fn percent_decoded(bytes: impl Iterator<Item = u8>) -> impl Iterator<Item = u8> {
    let mut bytes = bytes.peekable();
    let mut pending = None;
    std::iter::from_fn(move || {
        if let Some(byte) = pending.take() {
            return Some(byte);
        }
        let byte = bytes.next()?;
        if byte == b'%' {
            let hex = |b: &u8| (*b as char).to_digit(16);
            if let Some(hi) = bytes.peek().and_then(hex) {
                let first = bytes.next().unwrap();
                if let Some(lo) = bytes.peek().and_then(hex) {
                    bytes.next();
                    return Some((hi * 16 + lo) as u8);
                }
                // The first hex digit is literal, but leave the next byte
                // unconsumed: it could itself begin another `%XX` escape.
                pending = Some(first);
            }
        }
        Some(byte)
    })
}

#[derive(Debug, PartialEq, Eq)]
enum HyperlinkOp {
    End,
    Set(String),
    TooLong(usize),
}

/// Extract an `OSC 8` hyperlink update: `params;URI`.
///
/// Empty/oversized URIs end the current link; a missing `;` is malformed and
/// ignored. The `id=` params are not interpreted: only the URI identifies it.
fn hyperlink_payload(payload: OscPayload<'_>) -> Option<HyperlinkOp> {
    let (_, uri) = payload.split_once()?;
    let len = uri.len();
    if len == 0 {
        return Some(HyperlinkOp::End);
    }
    if len > crate::grid::MAX_HYPERLINK_URI {
        return Some(HyperlinkOp::TooLong(len));
    }
    // Lossy UTF-8 can expand bytes. Check the final size before allocating it.
    let text_len = uri.chars().map(char::len_utf8).sum();
    if text_len > crate::grid::MAX_HYPERLINK_URI {
        return Some(HyperlinkOp::TooLong(text_len));
    }
    let mut text = String::with_capacity(text_len);
    text.extend(uri.chars());
    Some(HyperlinkOp::Set(text))
}

/// Extract an `OSC 52` clipboard operation: `target;payload`.
///
/// Targets: `c` (clipboard), `p` (primary), `s` (selection), `0..7` (cut
/// buffers) and empty all map to the system clipboard; unknown targets are
/// ignored. `?` is a read request; anything else must be base64 text.
/// Invalid base64 or text exceeding `max_bytes` (including UTF-8 replacement
/// expansion) is dropped with a size-only warning.
fn clipboard_payload(payload: OscPayload<'_>, max_bytes: usize) -> Option<ClipboardOp> {
    let (target, data) = payload.split_once()?;
    let known_target = target.is_empty()
        || target == b"c"
        || target == b"p"
        || target == b"s"
        || (target.len() == 1 && (b'0'..=b'7').contains(&target[0]));
    if !known_target {
        log::debug!("OSC 52 unknown target ignored ({} bytes)", target.len());
        return None;
    }
    if data.first == b"?" && data.rest.is_empty() {
        return Some(ClipboardOp::Query);
    }
    // tmux wraps long base64 payloads with newlines; whitespace is not data.
    let encoded_len = data.bytes().filter(|b| !b.is_ascii_whitespace()).count();
    if encoded_len == 0 {
        return Some(ClipboardOp::Set(String::new()));
    }
    // Bound the decode: 4 base64 chars per 3 bytes (plus padding).
    if encoded_len > max_bytes.div_ceil(3).saturating_mul(4) {
        log::warn!(
            "OSC 52 payload ignored: {} bytes encoded (limit {max_bytes})",
            encoded_len
        );
        return None;
    }
    let mut filtered = Vec::with_capacity(encoded_len);
    filtered.extend(data.bytes().filter(|b| !b.is_ascii_whitespace()));
    let engine = base64::engine::general_purpose::STANDARD;
    let decoded = match engine
        .decode(&filtered)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&filtered))
    {
        Ok(decoded) => decoded,
        Err(e) => {
            log::warn!("OSC 52 payload is not valid base64 ({e})");
            return None;
        }
    };
    if decoded.len() > max_bytes {
        log::warn!(
            "OSC 52 payload ignored: {} bytes decoded (limit {max_bytes})",
            decoded.len()
        );
        return None;
    }
    let text = match String::from_utf8(decoded) {
        Ok(text) => text, // Reuse the decode allocation for valid text.
        Err(error) => {
            let text_len: usize = lossy_chars(error.as_bytes()).map(char::len_utf8).sum();
            if text_len > max_bytes {
                log::warn!(
                    "OSC 52 payload ignored: {text_len} bytes after UTF-8 conversion (limit {max_bytes})"
                );
                return None;
            }
            String::from_utf8_lossy(error.as_bytes()).into_owned()
        }
    };
    Some(ClipboardOp::Set(text))
}

/// Well-known OSC numbers, for readable log lines. Numbers cometty does
/// not interpret are still named here when the meaning is standard.
fn osc_name(num: &[u8]) -> Option<&'static str> {
    Some(match num {
        b"0" | b"1" | b"2" => "title",
        b"4" => "palette",
        b"7" => "cwd",
        b"8" => "hyperlink",
        b"9" | b"777" => "notification",
        b"10" | b"11" | b"12" => "colors",
        b"52" => "clipboard",
        b"104" => "reset colors",
        b"133" => "prompt marks",
        b"1337" => "iTerm2",
        b"7501" => "program status",
        _ => return None,
    })
}

/// One-line rendering of a detected OSC sequence for the log panel, e.g.
/// `2 (title): nvim | ~/dev` or `133 (prompt marks): A`.
/// Long payloads are truncated and control bytes escaped so a record stays
/// a single, readable line.
fn decoded_osc_summary(osc: &Osc<'_>) -> String {
    let num = osc.number;
    let mut summary = String::new();
    // Even a malformed, megabyte-long OSC number must have a bounded log.
    append_osc_preview(&mut summary, num.iter().copied(), num.len());
    summary.push_str(" (");
    summary.push_str(osc_name(num).unwrap_or("unknown"));
    if !HANDLED_OSC.contains(&num) {
        summary.push_str(", unhandled");
    }
    summary.push(')');
    let Some(payload) = osc.payload else {
        return summary;
    };
    summary.push_str(": ");
    // Clipboard payloads are private: never echo their contents.
    if num == b"52" {
        summary.push_str(&format!("<redacted, {} bytes>", payload.len()));
        return summary;
    }
    append_osc_preview(&mut summary, payload.bytes(), payload.len());
    summary
}

fn append_osc_preview(summary: &mut String, bytes: impl Iterator<Item = u8>, len: usize) {
    // Four bytes per scalar, plus one scalar to detect truncation. UTF-8
    // split across vte fragments remains intact in this bounded prefix.
    let prefix: Vec<u8> = bytes.take((OSC_SUMMARY_CHARS + 1) * 4).collect();
    let text = String::from_utf8_lossy(&prefix);
    for (shown, ch) in text.chars().enumerate() {
        if shown == OSC_SUMMARY_CHARS {
            summary.push_str(&format!("… ({len} bytes)"));
            break;
        }
        // Keep one line: control bytes (BEL, ESC, CR) become escapes.
        if ch.is_control() {
            summary.extend(ch.escape_debug());
        } else {
            summary.push(ch);
        }
    }
}

impl Terminal {
    pub(super) fn dispatch_osc(&mut self, params: &[&[u8]], bell_terminated: bool) {
        let Some(osc) = Osc::parse(params) else {
            log::debug!(
                "OSC no parameters [{}]",
                if bell_terminated { "BEL" } else { "ST" }
            );
            return;
        };
        // Log every OSC at debug, handled or not: shells emit plenty that
        // cometty ignores today (prompt marks, color queries, …)
        // and the panel should answer "did the app even see it?".
        log::debug!(
            "OSC {} [{}]",
            decoded_osc_summary(&osc),
            if bell_terminated { "BEL" } else { "ST" }
        );
        // Tracked OSC numbers: titles (0/1/2), cwd (7), hyperlinks (8),
        // notifications (9, 777), clipboard (52), and program status (7501).
        let Some(payload) = osc.payload else {
            return;
        };
        match osc.number {
            num if TITLE_OSC.contains(&num) => {
                self.title = title_payload(payload, self.max_title_chars);
                self.title_version += 1;
            }
            b"7" => {
                if let Some((host, cwd)) = cwd_payload_with_host(payload, self.max_title_chars) {
                    self.cwd_host = host;
                    self.cwd = Some(cwd);
                    self.cwd_version += 1;
                }
            }
            b"8" => match hyperlink_payload(payload) {
                Some(HyperlinkOp::End) => self.grid.set_hyperlink(None),
                Some(HyperlinkOp::Set(uri)) => self.grid.set_hyperlink(Some(&uri)),
                Some(HyperlinkOp::TooLong(bytes)) => self.grid.reject_oversized_hyperlink(bytes),
                None => {}
            },
            b"52" => {
                if let Some(op) = clipboard_payload(payload, MAX_CLIPBOARD_BYTES) {
                    self.pending_clipboard.push(op);
                }
            }
            b"9" if is_notification_9(payload) => self.pending_attention = true,
            b"133" => self.prompt_mark(payload),
            b"777" if payload.split_once().map_or(payload.first, |(op, _)| op) == b"notify" => {
                self.pending_attention = true
            }
            b"7501" => self.program_status(payload),
            _ => {}
        }
    }
    /// `OSC 133`: interpret semantic prompt marks on the primary screen only.
    fn prompt_mark(&mut self, payload: OscPayload<'_>) {
        if self.grid.is_alt() {
            return;
        }
        let Some(event) = crate::prompt::parse(payload.fields()) else {
            return;
        };
        let cursor = self.grid.cursor();
        let Some(row_id) = self.grid.live_row_id(cursor.y) else {
            return;
        };
        let abs_line = self.grid.history_dropped() + (self.grid.scrollback_len() + cursor.y) as u64;
        // If the previous command filled the exact right margin without a
        // trailing newline (`pending_wrap`), its output includes the last col.
        let col = if matches!(event, crate::prompt::Osc133::CommandEnd(_)) && self.pending_wrap {
            self.grid.cols()
        } else {
            cursor.x
        };
        let result = self
            .prompts
            .apply(event, crate::prompt::AbsPos { abs_line, col }, row_id);
        if result.job_ended {
            self.status.end_job();
        }
        if result.visual_changed {
            self.grid.bump_view();
        }
    }
    /// `OSC 7501`: validate one Program Status report and apply it, or
    /// answer the support query. Oversized reports are dropped before any
    /// byte is copied.
    fn program_status(&mut self, payload: OscPayload<'_>) {
        use crate::progstatus::{self, Message};
        if payload.len() > progstatus::MAX_PAYLOAD_BYTES {
            log::debug!("OSC 7501 report ignored: {} bytes", payload.len());
            return;
        }
        let bytes: Vec<u8> = payload.bytes().collect();
        match progstatus::parse(&bytes) {
            Ok(Message::Query) => self.push_response(progstatus::QUERY_REPLY),
            Ok(Message::Report(report)) => {
                if self.status.apply(report) {
                    self.pending_attention = true;
                }
            }
            // The reason names a rule and key, never report text.
            Err(reject) => log::debug!("OSC 7501 report ignored: {reject}"),
        }
    }
}

/// iTerm2's `OSC 9 ; message` notification, as opposed to ConEmu's
/// numbered `OSC 9 ; N ; …` subcommands (`9;4` progress, `9;9` cwd, …),
/// which share the number.
fn is_notification_9(payload: OscPayload<'_>) -> bool {
    let first = payload
        .split_once()
        .map_or(payload.first, |(first, _)| first);
    let subcommand = !first.is_empty() && first.iter().all(u8::is_ascii_digit);
    payload.len() > 0 && !subcommand
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::{
        parser,
        tests::{feed_str, test_terminal},
    };

    // Keep the parser-shape tests readable while production routes once.
    fn osc_title(params: &[&[u8]], max: usize) -> Option<String> {
        let osc = Osc::parse(params)?;
        TITLE_OSC.contains(&osc.number).then_some(())?;
        Some(title_payload(osc.payload?, max))
    }
    fn osc_cwd(params: &[&[u8]], max: usize) -> Option<String> {
        let osc = Osc::parse(params)?;
        (osc.number == b"7").then_some(())?;
        cwd_payload(osc.payload?, max)
    }
    fn osc_hyperlink(params: &[&[u8]]) -> Option<Option<String>> {
        let osc = Osc::parse(params)?;
        (osc.number == b"8").then_some(())?;
        hyperlink_payload(osc.payload?).map(|op| match op {
            HyperlinkOp::End | HyperlinkOp::TooLong(_) => None,
            HyperlinkOp::Set(uri) => Some(uri),
        })
    }
    fn osc_clipboard(params: &[&[u8]], max: usize) -> Option<ClipboardOp> {
        let osc = Osc::parse(params)?;
        (osc.number == b"52").then_some(())?;
        clipboard_payload(osc.payload?, max)
    }
    fn osc_summary(params: &[&[u8]]) -> String {
        Osc::parse(params).map_or_else(|| "no parameters".into(), |osc| decoded_osc_summary(&osc))
    }

    #[test]
    fn ignored_osc_dispatch_does_not_copy_payloads() {
        let long = vec![b'x'; 1 << 20];
        let params: [&[u8]; 2] = [b"999", &long];
        let osc = Osc::parse(&params).unwrap();
        let (calls, _, bytes) = crate::perf_bench::allocation_counts(|| {
            let summary = decoded_osc_summary(&osc);
            assert!(summary.len() < 250);
        });
        assert!(
            calls < 20 && bytes < 4096,
            "summary must not copy a megabyte"
        );
    }

    #[test]
    fn decoded_osc_preserves_fragment_boundaries_and_bounded_private_summaries() {
        assert_eq!(
            osc_clipboard(&[b"52", b"c", b"aG k=\n"], 10),
            Some(ClipboardOp::Set("hi".into()))
        );
        assert_eq!(osc_clipboard(&[b"52;c;?"], 10), Some(ClipboardOp::Query));
        assert_eq!(osc_clipboard(&[b"52", b"unknown", b"aGk="], 10), None);
        assert_eq!(osc_clipboard(&[b"52", b"c", b"aGk="], 1), None);
        assert_eq!(osc_clipboard(&[b"52"], 10), None);
        assert_eq!(
            osc_hyperlink(&[b"8", b"id=1", b"https://host/a", b"b"]),
            Some(Some("https://host/a;b".into()))
        );
        let payload = "中".repeat(200);
        let summary = osc_summary(&[b"999", payload.as_bytes()]);
        assert!(summary.ends_with("… (600 bytes)"));
        assert!(!summary.contains('\u{fffd}'));
        let number = vec![b'9'; 1 << 20];
        assert!(osc_summary(&[&number]).len() < 200);
        assert!(!osc_summary(&[b"52", b"c", b"secret"]).contains("secret"));
    }

    #[test]
    fn streaming_labels_match_full_transformations_without_prefix_trim_changes() {
        let cases: &[&[&[u8]]] = &[
            &[b" \x00abc     "],
            &[b"abc    suffix"],
            &["\u{2003}abc \u{2003}x\u{2003}".as_bytes()],
            &[b"\xff \xe4\xb8", b"\xad end \n"],
            &[b"file://host/a%20b%2Fc%%41%1%42%2%"],
            &[b"file:///", "é中".as_bytes(), b"%FF%C3%A9%F0%9F%92%A5"],
            &[b"file://host/\xff\xe4\xb8", b"%41"],
            &[b"file://host/abc   "],
            &[b"file://host"],
            &[b"http://host/path"],
            &[b"file:/", b"/path"],
            &[b"", b""],
        ];
        for pieces in cases {
            let payload = OscPayload {
                first: pieces[0],
                rest: &pieces[1..],
            };
            let joined: Vec<u8> = payload.bytes().collect();
            for max in [0, 1, 2, 3, 4, 5, 6, 9, 16, 256] {
                let cleaned: String = String::from_utf8_lossy(&joined)
                    .chars()
                    .filter(|c| !c.is_control())
                    .collect();
                let expected: String = cleaned.trim().chars().take(max.max(1)).collect();
                assert_eq!(
                    title_payload(payload, max),
                    expected,
                    "{pieces:?}, max={max}"
                );
                assert_eq!(
                    cwd_payload(payload, max),
                    reference_cwd(&joined, max),
                    "{pieces:?}, max={max}"
                );
            }
        }
        // All decoded byte values, including UTF-8 split at the bounded-prefix
        // edge, must match the old decode-entire-path-then-truncate semantics.
        let uri = format!(
            "file:///{}",
            (0..=255).map(|b| format!("%{b:02X}")).collect::<String>()
        );
        let payload = OscPayload {
            first: uri.as_bytes(),
            rest: &[],
        };
        for max in 1..=260 {
            assert_eq!(
                cwd_payload(payload, max),
                reference_cwd(uri.as_bytes(), max)
            );
        }
    }

    fn reference_cwd(bytes: &[u8], max: usize) -> Option<String> {
        let uri = String::from_utf8_lossy(bytes);
        let rest = uri.strip_prefix("file://")?;
        let path = &rest.as_bytes()[rest.find('/')?..];
        let mut decoded = Vec::new();
        let mut i = 0;
        while i < path.len() {
            if path[i] == b'%' && i + 2 < path.len() {
                let hi = (path[i + 1] as char).to_digit(16);
                let lo = (path[i + 2] as char).to_digit(16);
                if let (Some(hi), Some(lo)) = (hi, lo) {
                    decoded.push((hi * 16 + lo) as u8);
                    i += 3;
                    continue;
                }
            }
            decoded.push(path[i]);
            i += 1;
        }
        Some(
            String::from_utf8_lossy(&decoded)
                .chars()
                .take(max.max(1))
                .collect(),
        )
    }

    #[test]
    fn handler_allocations_follow_retained_limits_not_raw_payload_size() {
        let long = vec![b'x'; 1 << 20];
        let title = OscPayload {
            first: &long,
            rest: &[],
        };
        let stats = crate::perf_bench::allocation_stats(|| {
            assert_eq!(title_payload(title, 16).len(), 16);
        });
        assert!(stats.largest_request < 4096 && stats.live_delta == 0);

        let uri = format!("file://host/{}", "%E4%B8%AD".repeat(1 << 17));
        let cwd = OscPayload {
            first: uri.as_bytes(),
            rest: &[],
        };
        let stats = crate::perf_bench::allocation_stats(|| {
            assert_eq!(cwd_payload(cwd, 16).unwrap().chars().count(), 16);
        });
        assert!(stats.largest_request < 4096 && stats.live_delta == 0);

        // Oversized authority must also stay bounded and classify as non-local.
        let huge_host = format!("file://{}/tmp", "h".repeat(1 << 18));
        let cwd_huge = OscPayload {
            first: huge_host.as_bytes(),
            rest: &[],
        };
        let stats = crate::perf_bench::allocation_stats(|| {
            let (host, path) = cwd_payload_with_host(cwd_huge, 16).unwrap();
            assert_eq!(host, CwdHost::Oversized);
            assert_eq!(path, "/tmp");
        });
        assert!(stats.largest_request < 4096 && stats.live_delta == 0);

        let pieces: [&[u8]; 2] = [b"https://host/", &long];
        let link = OscPayload {
            first: b"id=1",
            rest: &pieces,
        };
        assert_eq!(
            crate::perf_bench::allocation_counts(|| {
                assert!(matches!(
                    hyperlink_payload(link),
                    Some(HyperlinkOp::TooLong(_))
                ));
            }),
            (0, 0, 0)
        );

        let pieces = [long.as_slice()];
        let clipboard = OscPayload {
            first: b"c",
            rest: &pieces,
        };
        assert_eq!(
            crate::perf_bench::allocation_counts(|| {
                assert_eq!(clipboard_payload(clipboard, 16), None);
            }),
            (0, 0, 0),
            "reject encoded size before joining/filtering/decoding"
        );
    }

    #[test]
    fn oversized_raw_oscs_never_apply_partial_supported_updates() {
        let chunk = [b'x'; 8192];
        for prefix in [
            b"0;".as_slice(),
            b"1;",
            b"2;",
            b"7;file:///",
            b"8;;https://host/",
            b"52;c;",
            b"999;",
        ] {
            for end in [b"\x07".as_slice(), b"\x1b\\", b"\x18", b"\x1a"] {
                let mut t = test_terminal(20, 2);
                t.feed(b"\x1b]2;kept\x07\x1b]7;file:///kept\x07\x1b]8;;https://kept\x07");
                let link = t.grid.current_hyperlink();
                let cwd_version = t.cwd_version();
                t.feed(b"\x1b]");
                t.feed(prefix);
                for _ in 0..=parser::MAX_RAW_OSC_BYTES / chunk.len() {
                    t.feed(&chunk);
                }
                t.feed(end);
                assert_eq!(t.title(), "kept", "prefix={prefix:?}, end={end:?}");
                assert_eq!(t.cwd(), Some("/kept"));
                assert_eq!(t.cwd_version(), cwd_version);
                assert_eq!(t.grid.current_hyperlink(), link);
                assert!(t.take_clipboard().is_empty());
                t.feed(b"\x1b]2;after\x07\x1b[31mOK");
                assert_eq!(t.title(), "after");
                assert_eq!(t.grid.cell(0, 0).unwrap().ch, 'O');
                assert_eq!(t.grid.cell(1, 0).unwrap().ch, 'K');
            }
        }
    }

    #[test]
    fn oversized_hyperlink_clears_current_link_without_interning_prefix() {
        let mut t = test_terminal(10, 2);
        t.feed(b"\x1b]8;;https://kept\x07");
        assert!(t.grid.current_hyperlink().is_some());
        t.feed(b"\x1b]8;id=1;https://host/");
        t.feed(&[b'x'; crate::grid::MAX_HYPERLINK_URI]);
        t.feed(b"\x07X");
        assert!(t.grid.current_hyperlink().is_none());
        assert!(t.grid.cell(0, 0).unwrap().hyperlink.is_none());
        let invalid = [0xff; crate::grid::MAX_HYPERLINK_URI / 2];
        let pieces = [invalid.as_slice()];
        assert!(
            matches!(
                hyperlink_payload(OscPayload {
                    first: b"",
                    rest: &pieces
                }),
                Some(HyperlinkOp::TooLong(_))
            ),
            "lossy URI expansion must respect the same byte cap"
        );
    }

    #[test]
    fn osc52_full_one_megabyte_transfer_still_works_with_chunked_wrapping() {
        let mut t = test_terminal(2, 1);
        let text = "a".repeat(MAX_CLIPBOARD_BYTES);
        let encoded = base64::engine::general_purpose::STANDARD.encode(&text);
        t.feed(b"\x1b]52;c;");
        for chunk in encoded.as_bytes().chunks(76) {
            t.feed(chunk);
            t.feed(b"\n ");
        }
        t.feed(b"\x1b");
        t.feed(b"\\OK");
        assert_eq!(t.take_clipboard(), vec![ClipboardOp::Set(text)]);
        assert_eq!(t.grid.cell(0, 0).unwrap().ch, 'O');
        assert_eq!(t.grid.cell(1, 0).unwrap().ch, 'K');
    }

    #[test]
    fn osc52_lossy_utf8_expansion_cannot_bypass_final_text_limit() {
        assert_eq!(osc_clipboard(&[b"52", b"c", b"/w=="], 2), None);
        assert_eq!(
            osc_clipboard(&[b"52", b"c", b"/w=="], 3),
            Some(ClipboardOp::Set("\u{fffd}".into()))
        );
        let encoded =
            base64::engine::general_purpose::STANDARD.encode(vec![0xff; MAX_CLIPBOARD_BYTES]);
        let pieces = [encoded.as_bytes()];
        let payload = OscPayload {
            first: b"c",
            rest: &pieces,
        };
        let stats = crate::perf_bench::allocation_stats(|| {
            assert_eq!(clipboard_payload(payload, MAX_CLIPBOARD_BYTES), None);
        });
        assert_eq!(stats.live_delta, 0);
        assert!(
            stats.largest_request <= encoded.len(),
            "no expanded 3 MiB text allocation"
        );
        assert!(stats.peak_delta <= (encoded.len() + MAX_CLIPBOARD_BYTES + 2) as i64);
    }

    #[test]
    fn osc_title_parser_shapes() {
        assert_eq!(osc_title(&[], 256), None);
        assert_eq!(osc_title(&[b"4", b"1;red"], 256), None);
        assert_eq!(osc_title(&[b"0", b"hi"], 256), Some("hi".to_string()));
        assert_eq!(
            osc_title(&[b"2;split;title"], 256),
            Some("split;title".to_string())
        );
        assert_eq!(osc_title(&[b"0"], 256), None);
    }

    #[test]
    fn osc_title_strips_control_chars() {
        // Embedded newline / BEL / ESC must not reach the tab bar or OS
        // window title (layout breakage / sequence smuggling).
        assert_eq!(
            osc_title(&[b"0", b"evil\ntitle"], 256),
            Some("eviltitle".to_string())
        );
        assert_eq!(osc_title(&[b"0", b"a\x07b"], 256), Some("ab".to_string()));
        assert_eq!(
            osc_title(&[b"2", b"\x1b]0;smuggled"], 256),
            Some("]0;smuggled".to_string())
        );
        // A title of only controls collapses to empty (stored, not ignored:
        // the shell explicitly set it).
        assert_eq!(osc_title(&[b"0", b"\x07\x07"], 256), Some("".to_string()));
        // Legitimate titles with `;`, `|` and unicode survive.
        assert_eq!(
            osc_title(&[b"0", "nvim | ~/dév".as_bytes()], 256),
            Some("nvim | ~/dév".to_string())
        );
        // End-to-end: fed sequence lands sanitized in the stored title.
        let mut t = test_terminal(10, 2);
        feed_str(&mut t, "\x1b]0;evil\ntitle\x07");
        assert_eq!(t.title(), "eviltitle");
    }

    #[test]
    fn osc_cwd_parser_shapes() {
        assert_eq!(
            osc_cwd(&[b"7", b"file://localhost/Users/x/dev"], 256),
            Some("/Users/x/dev".to_string())
        );
        assert_eq!(
            osc_cwd(&[b"7", b"file:///tmp"], 256),
            Some("/tmp".to_string())
        );
        // Percent escapes decode; spaces survive.
        assert_eq!(
            osc_cwd(&[b"7", b"file://host/tmp/a%20b%2Fc"], 256),
            Some("/tmp/a b/c".to_string())
        );
        // Non-file schemes, relative paths, and other OSC numbers are ignored.
        assert_eq!(osc_cwd(&[b"7", b"http://host/tmp"], 256), None);
        assert_eq!(osc_cwd(&[b"7", b"file://host"], 256), None);
        assert_eq!(osc_cwd(&[b"0", b"hi"], 256), None);
        assert_eq!(osc_cwd(&[b"7"], 256), None);
        // Truncation mirrors titles.
        assert_eq!(
            osc_cwd(&[b"7", b"file://host/abcde"], 3),
            Some("/ab".to_string())
        );
    }

    #[test]
    fn osc_summary_names_and_payload() {
        assert_eq!(osc_summary(&[b"2", b"nvim"]), "2 (title): nvim");
        assert_eq!(osc_summary(&[b"0"]), "0 (title)");
        assert_eq!(
            osc_summary(&[b"4", b"1", b"index"]),
            "4 (palette, unhandled): 1;index"
        );
        assert_eq!(osc_summary(&[b"133", b"A"]), "133 (prompt marks): A");
        assert_eq!(
            osc_summary(&[b"9999", b"x"]),
            "9999 (unknown, unhandled): x"
        );
        assert_eq!(osc_summary(&[]), "no parameters");
        // Unsplit single-param form, as seen with some terminators.
        assert_eq!(
            osc_summary(&[b"7;file://host/tmp"]),
            "7 (cwd): file://host/tmp"
        );
    }

    #[test]
    fn osc_summary_is_one_line_and_truncated() {
        let long = vec![b'x'; 4096];
        let params: [&[u8]; 3] = [b"52", b"c", &long];
        let summary = osc_summary(&params);
        assert!(
            summary.starts_with("52 (clipboard): <redacted"),
            "clipboard contents never reach the log: {summary}"
        );
        assert!(summary.contains("bytes>"), "redaction reports length");
        assert!(summary.len() < 200, "bounded line, got {}", summary.len());

        // Control bytes escape instead of breaking the log row.
        let escaped = osc_summary(&[b"9", b"a\nb\x07c"]);
        assert!(!escaped.contains('\n'));
        assert!(escaped.contains("\\n"));
    }

    #[test]
    fn osc8_hyperlink_parser_shapes() {
        assert_eq!(osc_hyperlink(&[]), None);
        assert_eq!(osc_hyperlink(&[b"0", b"x"]), None);
        assert_eq!(
            osc_hyperlink(&[b"8", b";https://a.b"]),
            Some(Some("https://a.b".to_string()))
        );
        assert_eq!(
            osc_hyperlink(&[b"8", b"id=7;https://a.b"]),
            Some(Some("https://a.b".to_string()))
        );
        assert_eq!(osc_hyperlink(&[b"8", b";"]), Some(None));
        // Malformed (no separator) is ignored rather than treated as a URI.
        assert_eq!(osc_hyperlink(&[b"8", b"id=7"]), None);
        assert_eq!(osc_hyperlink(&[b"7", b"file:///tmp"]), None);
    }
}
