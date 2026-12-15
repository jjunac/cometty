//! "What's new" after an upgrade: the embedded changelog, the rule for when
//! to show it, and the last-seen version marker (`docs/guide/sessions-and-updates.md#whats-new`).
//!
//! Everything except the marker I/O is pure. The changelog is
//! `CHANGELOG.md`, compiled in, so the popup works offline and for every way
//! of installing a new version. `scripts/release.py` adds each release's
//! entry in the release commit; a test below fails when the running version
//! has none.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::update::fsops;
use crate::update::version::{Version, parse_plain};

/// Log target for the marker and the popup.
pub(crate) const TARGET: &str = "cometty::whatsnew";

/// The changelog compiled into this binary.
pub(crate) const CHANGELOG: &str = include_str!("../CHANGELOG.md");

/// Most versions one popup lists; the rest are behind the GitHub link.
pub(crate) const MAX_ENTRIES: usize = 10;

/// The marker is one `X.Y.Z` line; anything longer is not ours.
const MARKER_CAP: u64 = 64;

/// The release page for `version`.
pub(crate) fn release_url(version: Version) -> String {
    format!("{}/tag/v{version}", crate::app::menu::RELEASES_URL)
}

// ---------------------------------------------------------------------------
// Changelog entries
// ---------------------------------------------------------------------------

/// One `## X.Y.Z - YYYY-MM-DD` section; `body` is its Markdown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Entry<'a> {
    pub version: Version,
    pub date: &'a str,
    pub body: &'a str,
}

/// The entries of `text` in file order. A heading that is not exactly
/// `## X.Y.Z - YYYY-MM-DD` is body text, so notes may contain their own `##`
/// lines.
pub(crate) fn parse_entries(text: &str) -> Vec<Entry<'_>> {
    let mut entries: Vec<Entry<'_>> = Vec::new();
    // Start of the open entry's body, and where its heading began.
    let mut open: Option<(Version, &str, usize)> = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let Some((version, date)) = heading(line) else {
            continue;
        };
        if let Some((v, d, body_start)) = open.take() {
            entries.push(Entry {
                version: v,
                date: d,
                body: text[body_start..start].trim(),
            });
        }
        open = Some((version, date, offset));
    }
    if let Some((v, d, body_start)) = open {
        entries.push(Entry {
            version: v,
            date: d,
            body: text[body_start..].trim(),
        });
    }
    entries
}

fn heading(line: &str) -> Option<(Version, &str)> {
    let rest = line.trim_end().strip_prefix("## ")?;
    let (version, date) = rest.split_once(" - ")?;
    let valid_date = date.len() == 10
        && date.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        });
    valid_date.then_some(())?;
    Some((parse_plain(version)?, date))
}

// ---------------------------------------------------------------------------
// The decision
// ---------------------------------------------------------------------------

/// What the popup lists: every version after the last one seen up to the
/// running one, newest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WhatsNew<'a> {
    pub running: Version,
    pub entries: Vec<Entry<'a>>,
    /// More versions were skipped than [`MAX_ENTRIES`] lists.
    pub more: bool,
}

/// What launch does about the popup and the marker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Decision<'a> {
    /// Same or older version: no popup, marker untouched.
    Nothing,
    /// No usable marker, or a newer version with no entry to show: write the
    /// marker, show nothing.
    RecordOnly,
    /// A newer version with entries: show them; the marker is written when
    /// the user closes the popup.
    Show(WhatsNew<'a>),
}

/// The launch rule. A missing or unreadable `stored` marker is a first
/// launch and records silently, so existing users are not shown history they
/// never missed.
pub(crate) fn decide<'a>(
    stored: Option<&str>,
    running: Version,
    entries: &[Entry<'a>],
) -> Decision<'a> {
    let Some(last) = stored.and_then(|s| parse_plain(s.trim())) else {
        return Decision::RecordOnly;
    };
    if running <= last {
        return Decision::Nothing;
    }
    let mut fresh: Vec<Entry<'a>> = entries
        .iter()
        .filter(|e| e.version > last && e.version <= running)
        .copied()
        .collect();
    if fresh.is_empty() {
        return Decision::RecordOnly;
    }
    fresh.sort_by_key(|e| std::cmp::Reverse(e.version));
    let more = fresh.len() > MAX_ENTRIES;
    fresh.truncate(MAX_ENTRIES);
    Decision::Show(WhatsNew {
        running,
        entries: fresh,
        more,
    })
}

/// The window opened from the menu: the newest entry at or below `running`,
/// or `None` when the changelog has nothing that old.
pub(crate) fn current<'a>(running: Version, entries: &[Entry<'a>]) -> Option<WhatsNew<'a>> {
    let newest = entries
        .iter()
        .filter(|e| e.version <= running)
        .max_by_key(|e| e.version)?;
    Some(WhatsNew {
        running,
        entries: vec![*newest],
        more: false,
    })
}

// ---------------------------------------------------------------------------
// Markdown subset
// ---------------------------------------------------------------------------

/// A block of the subset `release.py` emits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Block<'a> {
    Heading(&'a str),
    Bullet(Vec<Inline<'a>>),
    Paragraph(Vec<Inline<'a>>),
    /// A `<summary>` line; [`parse_blocks`] folds it into the enclosing
    /// [`Block::Details`], so it only appears for a stray one outside it.
    Summary(&'a str),
    /// `<details><summary>…</summary>…</details>`, collapsed by default.
    Details {
        summary: &'a str,
        blocks: Vec<Block<'a>>,
    },
}

/// A span inside a bullet or paragraph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Inline<'a> {
    Text(&'a str),
    Bold(&'a str),
    Code(&'a str),
    Link { label: &'a str, url: &'a str },
}

/// Parses an entry body. Unknown HTML lines are dropped and nothing is
/// executed or fetched; links are only data for the caller's allowlisted
/// opener.
pub(crate) fn parse_blocks(body: &str) -> Vec<Block<'_>> {
    let mut lines = body.lines().map(str::trim);
    parse_lines(&mut lines, false)
}

fn parse_lines<'a>(lines: &mut impl Iterator<Item = &'a str>, nested: bool) -> Vec<Block<'a>> {
    let mut blocks = Vec::new();
    let mut paragraph: Vec<&'a str> = Vec::new();
    // Joins the lines of one paragraph with spaces; they are slices of the
    // same body, so a multi-line paragraph is kept as separate text spans.
    fn flush<'a>(paragraph: &mut Vec<&'a str>, blocks: &mut Vec<Block<'a>>) {
        let mut spans = Vec::new();
        for (i, line) in paragraph.drain(..).enumerate() {
            if i > 0 {
                spans.push(Inline::Text(" "));
            }
            spans.extend(parse_inline(line));
        }
        if !spans.is_empty() {
            blocks.push(Block::Paragraph(spans));
        }
    }
    while let Some(line) = lines.next() {
        if line.is_empty() {
            flush(&mut paragraph, &mut blocks);
        } else if nested && line.starts_with("</details>") {
            flush(&mut paragraph, &mut blocks);
            return blocks;
        } else if line.starts_with("<details") {
            flush(&mut paragraph, &mut blocks);
            blocks.push(details_of(parse_lines(lines, true)));
        } else if let Some(text) = line.strip_prefix("<summary>") {
            let text = text.strip_suffix("</summary>").unwrap_or(text);
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Summary(text.trim()));
        } else if let Some(text) = heading_text(line) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Heading(text));
        } else if let Some(text) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Bullet(parse_inline(text.trim())));
        } else if line.starts_with('<') && line.ends_with('>') {
            // Any other HTML-only line is dropped.
        } else {
            paragraph.push(line);
        }
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

/// Turns the blocks of a `<details>` into [`Block::Details`]: a leading
/// `<summary>` becomes the summary text.
fn details_of(mut inner: Vec<Block<'_>>) -> Block<'_> {
    let summary = match inner.first() {
        Some(Block::Summary(text)) => Some(*text),
        _ => None,
    };
    if summary.is_some() {
        inner.remove(0);
    }
    Block::Details {
        summary: summary.unwrap_or("Details"),
        blocks: inner,
    }
}

fn heading_text(line: &str) -> Option<&str> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let text = line[hashes..].strip_prefix(' ')?;
    Some(text.trim())
}

/// Splits `text` into plain, `**bold**`, `` `code` ``, `[label](url)` and bare
/// `http(s)://` spans. An unmatched marker stays plain text.
pub(crate) fn parse_inline(text: &str) -> Vec<Inline<'_>> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut plain = 0;
    let mut i = 0;
    while i < bytes.len() {
        let span = match bytes[i] {
            b'*' if text[i..].starts_with("**") => bold_at(text, i),
            b'`' => code_at(text, i),
            b'[' => link_at(text, i),
            b'h' if i == 0 || matches!(bytes[i - 1], b' ' | b'(') => bare_url_at(text, i),
            _ => None,
        };
        match span {
            Some((inline, end)) => {
                if plain < i {
                    out.push(Inline::Text(&text[plain..i]));
                }
                out.push(inline);
                i = end;
                plain = end;
            }
            None => i += 1,
        }
    }
    if plain < text.len() {
        out.push(Inline::Text(&text[plain..]));
    }
    out
}

type Span<'a> = Option<(Inline<'a>, usize)>;

fn bold_at(text: &str, i: usize) -> Span<'_> {
    let inner = &text[i + 2..];
    let len = inner.find("**").filter(|&n| n > 0)?;
    Some((Inline::Bold(&inner[..len]), i + 2 + len + 2))
}

fn code_at(text: &str, i: usize) -> Span<'_> {
    let inner = &text[i + 1..];
    let len = inner.find('`').filter(|&n| n > 0)?;
    Some((Inline::Code(&inner[..len]), i + 1 + len + 1))
}

fn link_at(text: &str, i: usize) -> Span<'_> {
    let rest = &text[i + 1..];
    let label_len = rest.find("](")?;
    let after = &rest[label_len + 2..];
    let url_len = after.find(')')?;
    let (label, url) = (&rest[..label_len], &after[..url_len]);
    if label.is_empty() || url.is_empty() || url.contains(char::is_whitespace) {
        return None;
    }
    Some((
        Inline::Link { label, url },
        i + 1 + label_len + 2 + url_len + 1,
    ))
}

fn bare_url_at(text: &str, i: usize) -> Span<'_> {
    let rest = &text[i..];
    if !(rest.starts_with("http://") || rest.starts_with("https://")) {
        return None;
    }
    let len = rest
        .find(|c: char| c.is_whitespace() || c == ')')
        .unwrap_or(rest.len());
    let url = rest[..len].trim_end_matches(['.', ',', ';']);
    if !url.contains("://") || url.ends_with("://") {
        return None;
    }
    Some((Inline::Link { label: url, url }, i + url.len()))
}

// ---------------------------------------------------------------------------
// Last-seen marker
// ---------------------------------------------------------------------------

/// `${XDG_STATE_HOME:-$HOME/.local/state}/cometty/last-version`, with the same
/// base rules as the session snapshot.
pub(crate) fn marker_path() -> Option<PathBuf> {
    path_from(
        std::env::var_os("XDG_STATE_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

fn path_from(state_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    Some(crate::session::state_base(state_home, home)?.join("cometty/last-version"))
}

/// The marker's text, or `None` when it is missing, unreadable, or larger
/// than a version line could be.
pub(crate) fn read_marker(path: &Path) -> Option<String> {
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(MARKER_CAP + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= MARKER_CAP).then_some(text)
}

/// Records `version` as the last one seen unless the marker already holds
/// that version or a newer one. Returns whether it wrote. The write is
/// atomic, so a crash leaves the old marker.
pub(crate) fn record(path: &Path, version: Version) -> io::Result<bool> {
    if let Some(stored) = read_marker(path).and_then(|s| parse_plain(s.trim()))
        && stored >= version
    {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fsops::write_atomic(path, format!("{version}\n").as_bytes())?;
    Ok(true)
}

/// Writes the marker on a detached thread, so the UI thread never touches the
/// disk. Failure is logged; the popup then shows again next launch.
pub(crate) fn spawn_record(path: PathBuf, version: Version) {
    let spawned = std::thread::Builder::new()
        .name("whatsnew-record".into())
        .spawn(move || match record(&path, version) {
            Ok(true) => log::debug!(target: TARGET, "recorded {version} as the last seen version"),
            Ok(false) => log::debug!(target: TARGET, "marker already at {version} or newer"),
            Err(e) => log::warn!(target: TARGET, "could not record {version}: {e}"),
        });
    if let Err(e) = spawned {
        log::warn!(target: TARGET, "could not start the marker write: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(major: u64, minor: u64, patch: u64) -> Version {
        Version {
            major,
            minor,
            patch,
        }
    }

    const SAMPLE: &str = "\
# Changelog

Intro text.

## 0.3.5 - 2026-12-01

### Features

- **theme:** bold is bright (a7d58f4)

<details>
<summary>Maintenance</summary>

- **ci:** one runner (d63865e)

</details>

**Full Changelog**: https://github.com/jjunac/cometty/compare/v0.3.4...v0.3.5

## 0.3.4 - 2026-11-30

## Not a version

- fix zoom (1dcbf8a)
";

    #[test]
    fn parses_entries_in_file_order_with_trimmed_bodies() {
        let entries = parse_entries(SAMPLE);
        assert_eq!(
            entries
                .iter()
                .map(|e| (e.version, e.date))
                .collect::<Vec<_>>(),
            [(v(0, 3, 5), "2026-12-01"), (v(0, 3, 4), "2026-11-30")]
        );
        assert!(entries[0].body.starts_with("### Features"));
        assert!(entries[0].body.ends_with("compare/v0.3.4...v0.3.5"));
        // A non-version `##` line is body text, not a boundary.
        assert!(entries[1].body.starts_with("## Not a version"));
        assert!(entries[1].body.ends_with("- fix zoom (1dcbf8a)"));
    }

    #[test]
    fn malformed_headings_are_not_entries() {
        for line in [
            "## 0.3 - 2026-12-01",
            "## 0.3.05 - 2026-12-01",
            "## v0.3.5 - 2026-12-01",
            "## 0.3.5 - 2026-12-1",
            "## 0.3.5 - 2026/12/01",
            "## 0.3.5",
            "### 0.3.5 - 2026-12-01",
        ] {
            assert!(parse_entries(line).is_empty(), "{line}");
        }
        assert!(parse_entries("").is_empty());
    }

    fn entry(version: Version) -> Entry<'static> {
        Entry {
            version,
            date: "2026-01-01",
            body: "- x",
        }
    }

    fn all() -> Vec<Entry<'static>> {
        vec![
            entry(v(0, 3, 5)),
            entry(v(0, 3, 4)),
            entry(v(0, 3, 3)),
            entry(v(0, 2, 0)),
        ]
    }

    fn shown(decision: Decision<'_>) -> (Vec<Version>, bool) {
        match decision {
            Decision::Show(w) => (w.entries.iter().map(|e| e.version).collect(), w.more),
            other => panic!("expected Show, got {other:?}"),
        }
    }

    #[test]
    fn a_missing_or_unreadable_marker_records_silently() {
        for stored in [None, Some(""), Some("garbage"), Some("1.2"), Some("v0.3.5")] {
            assert_eq!(
                decide(stored, v(0, 3, 5), &all()),
                Decision::RecordOnly,
                "{stored:?}"
            );
        }
    }

    #[test]
    fn the_same_or_an_older_running_version_shows_nothing() {
        for stored in ["0.3.5", "0.3.5\n", "0.4.0", "1.0.0"] {
            assert_eq!(
                decide(Some(stored), v(0, 3, 5), &all()),
                Decision::Nothing,
                "{stored:?}"
            );
        }
    }

    #[test]
    fn a_newer_version_lists_every_skipped_one_newest_first() {
        let got = shown(decide(Some("0.3.3\n"), v(0, 3, 5), &all()));
        assert_eq!(got, (vec![v(0, 3, 5), v(0, 3, 4)], false));
        // The marker's own version and entries beyond the running one are out.
        let got = shown(decide(Some("0.2.0"), v(0, 3, 4), &all()));
        assert_eq!(got, (vec![v(0, 3, 4), v(0, 3, 3)], false));
        // Unsorted input still lists newest first.
        let mut shuffled = all();
        shuffled.reverse();
        let got = shown(decide(Some("0.1.0"), v(0, 3, 5), &shuffled));
        assert_eq!(got.0, vec![v(0, 3, 5), v(0, 3, 4), v(0, 3, 3), v(0, 2, 0)]);
    }

    #[test]
    fn the_list_is_capped_and_flags_the_rest() {
        let many: Vec<_> = (1..=MAX_ENTRIES as u64 + 3)
            .map(|p| entry(v(1, 0, p)))
            .collect();
        let got = shown(decide(
            Some("1.0.0"),
            v(1, 0, MAX_ENTRIES as u64 + 3),
            &many,
        ));
        assert_eq!(got.0.len(), MAX_ENTRIES);
        assert_eq!(got.0[0], v(1, 0, MAX_ENTRIES as u64 + 3), "newest kept");
        assert!(got.1);
        // Exactly the cap is not "more".
        let exact: Vec<_> = (1..=MAX_ENTRIES as u64)
            .map(|p| entry(v(1, 0, p)))
            .collect();
        let got = shown(decide(Some("1.0.0"), v(1, 0, MAX_ENTRIES as u64), &exact));
        assert!(!got.1 && got.0.len() == MAX_ENTRIES);
    }

    #[test]
    fn a_newer_version_with_no_entry_records_without_a_popup() {
        assert_eq!(
            decide(Some("0.3.5"), v(0, 4, 0), &all()),
            Decision::RecordOnly
        );
        assert_eq!(
            decide(Some("0.1.0"), v(0, 1, 5), &all()),
            Decision::RecordOnly
        );
    }

    #[test]
    fn current_is_the_newest_entry_at_or_below_the_running_version() {
        let w = current(v(0, 3, 5), &all()).unwrap();
        assert_eq!(w.entries[0].version, v(0, 3, 5));
        // A dev build ahead of the changelog shows the latest known entry.
        let w = current(v(0, 9, 0), &all()).unwrap();
        assert_eq!(w.entries[0].version, v(0, 3, 5));
        assert_eq!(current(v(0, 1, 0), &all()), None);
        assert_eq!(current(v(0, 3, 5), &[]), None);
    }

    /// `scripts/release.py` adds the entry in the release commit; this fails a
    /// hand-bumped version, or an edit that breaks the format the popup parses.
    #[test]
    fn the_embedded_changelog_covers_the_running_version() {
        let entries = parse_entries(CHANGELOG);
        assert!(!entries.is_empty(), "no entries parsed from CHANGELOG.md");
        assert!(
            entries.windows(2).all(|w| w[0].version > w[1].version),
            "entries must be unique and newest first"
        );
        let running = parse_plain(crate::update::RUNNING_VERSION).expect("X.Y.Z");
        let top = entries[0].version;
        assert!(
            entries.iter().any(|e| e.version == running),
            "CHANGELOG.md has no `## {running} - YYYY-MM-DD` entry; \
             `make release` adds it, or write it by hand"
        );
        assert!(top <= running, "CHANGELOG.md lists {top}, above {running}");
        assert!(entries.iter().all(|e| !e.body.is_empty()));
    }

    #[test]
    fn blocks_cover_the_release_notes_subset() {
        let blocks = parse_blocks(parse_entries(SAMPLE)[0].body);
        assert_eq!(
            blocks,
            vec![
                Block::Heading("Features"),
                Block::Bullet(vec![
                    Inline::Bold("theme:"),
                    Inline::Text(" bold is bright (a7d58f4)"),
                ]),
                Block::Details {
                    summary: "Maintenance",
                    blocks: vec![Block::Bullet(vec![
                        Inline::Bold("ci:"),
                        Inline::Text(" one runner (d63865e)"),
                    ])],
                },
                Block::Paragraph(vec![
                    Inline::Bold("Full Changelog"),
                    Inline::Text(": "),
                    Inline::Link {
                        label: "https://github.com/jjunac/cometty/compare/v0.3.4...v0.3.5",
                        url: "https://github.com/jjunac/cometty/compare/v0.3.4...v0.3.5",
                    },
                ]),
            ]
        );
    }

    #[test]
    fn inline_spans() {
        assert_eq!(
            parse_inline("use `cargo run` and **bold** [docs](https://x.y/z) end"),
            vec![
                Inline::Text("use "),
                Inline::Code("cargo run"),
                Inline::Text(" and "),
                Inline::Bold("bold"),
                Inline::Text(" "),
                Inline::Link {
                    label: "docs",
                    url: "https://x.y/z"
                },
                Inline::Text(" end"),
            ]
        );
        assert_eq!(
            parse_inline("see (https://a.b/c). ok"),
            vec![
                Inline::Text("see ("),
                Inline::Link {
                    label: "https://a.b/c",
                    url: "https://a.b/c"
                },
                Inline::Text("). ok"),
            ]
        );
    }

    #[test]
    fn unmatched_markers_and_non_ascii_stay_plain() {
        for text in [
            "a ** b",
            "tick ` alone",
            "[no url]",
            "[a](b c)",
            "héllo ✓ wörld",
            "http://",
            "ahttps://x.y",
        ] {
            assert_eq!(parse_inline(text), vec![Inline::Text(text)], "{text}");
        }
        assert_eq!(
            parse_inline("é**ü**✓"),
            vec![Inline::Text("é"), Inline::Bold("ü"), Inline::Text("✓")]
        );
        assert!(parse_inline("").is_empty());
    }

    #[test]
    fn other_html_is_dropped_and_paragraph_lines_join() {
        let blocks = parse_blocks("<br>\n\nfirst line\nsecond line\n\n<div>");
        assert_eq!(
            blocks,
            vec![Block::Paragraph(vec![
                Inline::Text("first line"),
                Inline::Text(" "),
                Inline::Text("second line"),
            ])]
        );
        // An unterminated `<details>` still yields its blocks.
        let blocks = parse_blocks("<details>\n<summary>S</summary>\n- a\n");
        assert_eq!(
            blocks,
            vec![Block::Details {
                summary: "S",
                blocks: vec![Block::Bullet(vec![Inline::Text("a")])],
            }]
        );
    }

    #[test]
    fn marker_path_uses_the_session_state_base() {
        assert_eq!(
            path_from(None, Some(PathBuf::from("/home/u"))),
            Some(PathBuf::from("/home/u/.local/state/cometty/last-version"))
        );
        assert_eq!(
            path_from(
                Some(PathBuf::from("/state")),
                Some(PathBuf::from("/home/u"))
            ),
            Some(PathBuf::from("/state/cometty/last-version"))
        );
        assert_eq!(
            path_from(Some(PathBuf::from("relative")), None),
            None,
            "a relative XDG_STATE_HOME is ignored"
        );
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cometty-whatsnew-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn record_writes_atomically_and_never_goes_backwards() {
        let dir = temp_dir("record");
        let path = dir.join("nested/cometty/last-version");
        assert_eq!(read_marker(&path), None);

        assert!(record(&path, v(0, 3, 4)).unwrap());
        assert_eq!(read_marker(&path).as_deref(), Some("0.3.4\n"));
        assert!(record(&path, v(0, 3, 5)).unwrap());
        assert_eq!(read_marker(&path).as_deref(), Some("0.3.5\n"));
        // Same or older: no write.
        assert!(!record(&path, v(0, 3, 5)).unwrap());
        assert!(!record(&path, v(0, 3, 1)).unwrap());
        assert_eq!(read_marker(&path).as_deref(), Some("0.3.5\n"));
        // No temporary sibling is left behind.
        let names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["last-version"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_corrupt_or_oversized_marker_is_replaced() {
        let dir = temp_dir("corrupt");
        let path = dir.join("last-version");
        fs::write(&path, "not a version\n").unwrap();
        assert!(record(&path, v(0, 3, 5)).unwrap());
        assert_eq!(read_marker(&path).as_deref(), Some("0.3.5\n"));

        fs::write(&path, "9".repeat(1000)).unwrap();
        assert_eq!(read_marker(&path), None, "over the cap is not ours");
        assert!(record(&path, v(0, 3, 5)).unwrap());
        assert_eq!(read_marker(&path).as_deref(), Some("0.3.5\n"));
        fs::remove_dir_all(&dir).unwrap();
    }
}
