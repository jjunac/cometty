use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::config::LinksConfig;
use crate::grid::{Cell, Grid, RowWrap};

use super::detect::detect_links_in_row_with_prober;
use super::path::{ProbeCache, clean_path, resolve_osc8_uri_with_prober};
use super::*;

fn cells(text: &str) -> Vec<Cell> {
    text.chars()
        .map(|ch| Cell {
            ch,
            ..Default::default()
        })
        .collect()
}

fn spans(text: &str) -> Vec<(usize, usize)> {
    detect_urls(&cells(text))
        .into_iter()
        .map(|s| (s.start, s.end))
        .collect()
}

fn mock_ctx<'a>(cwd: Option<&'a str>, home: Option<&'a str>) -> LinkContext<'a> {
    LinkContext {
        detect_urls: true,
        open_files: true,
        detect_paths: true,
        cwd,
        home,
        local_host: Some("MacBook.local"),
        platform: Platform::Macos,
    }
}

fn detect_mock(text: &str, ctx: &LinkContext<'_>, existing: &[&str]) -> Vec<DetectedLink> {
    let set: HashSet<PathBuf> = existing.iter().map(PathBuf::from).collect();
    let mut prober = ProbeCache::new(|p: &Path| set.contains(&clean_path(p)), MAX_PATH_PROBES);
    detect_links_in_row_with_prober(&cells(text), ctx, &mut prober)
}

#[test]
fn detects_schemes_and_www() {
    assert_eq!(spans("see https://example.com now"), vec![(4, 22)]);
    assert_eq!(spans("HTTP://EXAMPLE.COM"), vec![(0, 17)]);
    assert_eq!(spans("www.example.com"), vec![(0, 14)]);
    assert_eq!(spans("ftp://host/file"), vec![(0, 14)]);
    assert_eq!(spans("mailto:a@b.c"), vec![(0, 11)]);
    // Web-only `detect_urls` never emits `file://`.
    assert!(spans("file:///tmp/x").is_empty());
    // A nested prefix stays one link, not two overlapping ones.
    assert_eq!(spans("https://www.example.com"), vec![(0, 22)]);
}

#[test]
fn rejects_non_urls_and_prefix_soup() {
    assert!(spans("plain text").is_empty());
    // No word boundary: part of a larger token.
    assert!(spans("xhttps://example.com").is_empty());
    assert!(spans("awww.example.com").is_empty());
    // Bare scheme with nothing after it.
    assert!(spans("http://").is_empty());
    assert!(spans("https:// ").is_empty());
}

#[test]
fn trims_sentence_punctuation_and_brackets() {
    assert_eq!(spans("(https://example.com)."), vec![(1, 19)]);
    assert_eq!(spans("see https://x.y, then"), vec![(4, 14)]);
    // Balanced brackets survive; unbalanced closers are trimmed.
    assert_eq!(spans("https://x.y/a(b)"), vec![(0, 15)]);
    assert_eq!(spans("https://x.y/a(b))"), vec![(0, 15)]);
    assert_eq!(trim_url("https://x.y/a(b)"), "https://x.y/a(b)");
    assert_eq!(trim_url("https://x.y!"), "https://x.y");
}

#[test]
fn multiple_urls_and_wide_cells() {
    let row = cells("https://a.b and https://c.d");
    let found = detect_urls(&row);
    assert_eq!(found.len(), 2);
    assert_eq!((found[0].start, found[0].end), (0, 10));
    assert_eq!((found[1].start, found[1].end), (16, 26));
    // A wide cell before the URL shifts columns but not bytes.
    let mut wide = cells("中 https://a.b");
    wide[0].width = 2;
    wide.insert(
        1,
        Cell {
            width: 0,
            ..Default::default()
        },
    );
    let found = detect_urls(&wide);
    assert_eq!((found[0].start, found[0].end), (3, 13));
    assert_eq!(url_text(&wide, found[0]), "https://a.b");
}

#[test]
fn detected_url_at_resolves_continuations() {
    let row = cells("https://a.b tail");
    assert_eq!(detected_url_at(&row, 3).as_deref(), Some("https://a.b"));
    assert_eq!(detected_url_at(&row, 0).as_deref(), Some("https://a.b"));
    assert_eq!(detected_url_at(&row, 12), None, "outside the URL");
    // A wide cell before the URL shifts columns but not bytes; a click
    // anywhere in the URL (continuation included) resolves to its lead.
    let mut wide = cells("中https://a.b");
    wide[0].width = 2;
    wide.insert(
        1,
        Cell {
            width: 0,
            ..Default::default()
        },
    );
    assert_eq!(detected_url_at(&wide, 2).as_deref(), Some("https://a.b"));
    assert_eq!(detected_url_at(&wide, 3).as_deref(), Some("https://a.b"));
}

#[test]
fn hint_runs_merge_osc8_and_prefer_it_over_detection() {
    let mut row = cells("link https://a.b");
    // OSC 8 on the word `link`.
    for c in row.iter_mut().take(4) {
        c.hyperlink = Some(7);
    }
    let runs = hint_runs(&row, true);
    assert_eq!(runs, vec![(0, 3), (5, 15)]);
    // The URL itself is an OSC 8 link: detection must not duplicate it.
    let mut row2 = cells("https://a.b");
    for c in row2.iter_mut() {
        c.hyperlink = Some(1);
    }
    assert_eq!(hint_runs(&row2, true), vec![(0, 10)]);
    // URL detection can be disabled.
    assert_eq!(hint_runs(&row, false), vec![(0, 3)]);
}

#[test]
fn hint_view_hit_covers_wide_runs() {
    let view = HintView {
        rows: vec![vec![(2, 4)]],
    };
    assert!(!view.hit(0, 1, 1));
    assert!(view.hit(0, 2, 1));
    assert!(view.hit(0, 4, 1));
    assert!(!view.hit(0, 5, 1));
    assert!(!view.hit(1, 2, 1));
    // Wide cell starting inside the run is hit from both halves.
    assert!(view.hit(0, 4, 2));
    assert!(!view.is_empty());
    assert!(HintView::default().is_empty());
}

#[test]
fn www_detection_round_trips_to_open() {
    let row = cells("see www.example.com/x now");
    let url = detected_url_at(&row, 5).expect("www. must be detected");
    assert_eq!(url, "https://www.example.com/x");
    for platform in [Platform::Macos, Platform::Linux, Platform::Windows] {
        assert!(
            open_command(&url, platform).is_some(),
            "normalized www. URL must open on {platform:?}"
        );
    }
    let row = cells("WWW.EXAMPLE.COM");
    assert_eq!(
        detected_url_at(&row, 0).as_deref(),
        Some("https://WWW.EXAMPLE.COM")
    );
}

#[test]
fn detects_local_paths_file_urls_locations_and_skips_prose() {
    let ctx = mock_ctx(Some("/work/repo"), Some("/Users/me"));
    let existing = &[
        "/etc/hosts",
        "/Users/me/notes.md",
        "/Users/me/My Notes.md",
        "/work/repo/src/links.rs",
        "/work/repo/README.md",
        "/work/repo/.gitignore",
        "/work/repo/docs",
        "/work/repo/docs/",
        "/work/other/Cargo.toml",
        "/usr/local/bin",
        "/usr/bin",
    ];

    // Absolute, home, explicit relative, implicit relative, dotfile, extension.
    let found = detect_mock("open /etc/hosts now", &ctx, existing);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].span.start, found[0].span.end), (5, 14));
    assert_eq!(
        found[0].target,
        LinkTarget::File(FileTarget {
            path: PathBuf::from("/etc/hosts"),
            line: None,
            col: None,
        })
    );

    let found = detect_mock("see ~/notes.md.", &ctx, existing);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].span.start, found[0].span.end), (4, 13));
    assert_eq!(
        found[0].target,
        LinkTarget::File(FileTarget {
            path: PathBuf::from("/Users/me/notes.md"),
            line: None,
            col: None,
        })
    );

    // Compiler output with :line:col and trailing `:`.
    let found = detect_mock("  --> src/links.rs:42:10:", &ctx, existing);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].span.start, found[0].span.end), (6, 23));
    assert_eq!(
        found[0].target,
        LinkTarget::File(FileTarget {
            path: PathBuf::from("/work/repo/src/links.rs"),
            line: Some(42),
            col: Some(10),
        })
    );

    // TypeScript/MSVC `(line,col)` format.
    let found = detect_mock("src/links.rs(42,10): error", &ctx, existing);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].span.start, found[0].span.end), (0, 18));
    assert_eq!(
        found[0].target,
        LinkTarget::File(FileTarget {
            path: PathBuf::from("/work/repo/src/links.rs"),
            line: Some(42),
            col: Some(10),
        })
    );

    // Explicit `./` and `../` plus single-file `README.md`, `.gitignore`, `docs/`.
    let found = detect_mock("./src/links.rs README.md .gitignore docs/", &ctx, existing);
    assert_eq!(found.len(), 4);
    assert_eq!(
        found[0].target,
        LinkTarget::File(FileTarget {
            path: PathBuf::from("/work/repo/src/links.rs"),
            line: None,
            col: None,
        })
    );
    assert_eq!(
        found[1].target,
        LinkTarget::File(FileTarget {
            path: PathBuf::from("/work/repo/README.md"),
            line: None,
            col: None,
        })
    );
    assert_eq!(
        found[2].target,
        LinkTarget::File(FileTarget {
            path: PathBuf::from("/work/repo/.gitignore"),
            line: None,
            col: None,
        })
    );

    // `git diff` a/ and b/ prefixes fall back to stripped path.
    let found = detect_mock("+++ b/src/links.rs", &ctx, existing);
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].target,
        LinkTarget::File(FileTarget {
            path: PathBuf::from("/work/repo/src/links.rs"),
            line: None,
            col: None,
        })
    );

    // Quoted path with spaces.
    let found = detect_mock("File \"/Users/me/My Notes.md\", line 5", &ctx, existing);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].span.start, found[0].span.end), (6, 26));
    assert_eq!(
        found[0].target,
        LinkTarget::File(FileTarget {
            path: PathBuf::from("/Users/me/My Notes.md"),
            line: None,
            col: None,
        })
    );

    // Flag value after `=` and colon-separated PATH.
    let found = detect_mock(
        "--config=/etc/hosts PATH=/usr/local/bin:/usr/bin",
        &ctx,
        existing,
    );
    assert_eq!(found.len(), 3);
    assert_eq!(
        found[0].target,
        LinkTarget::File(FileTarget {
            path: PathBuf::from("/etc/hosts"),
            line: None,
            col: None,
        })
    );
    assert_eq!(
        found[1].target,
        LinkTarget::File(FileTarget {
            path: PathBuf::from("/usr/local/bin"),
            line: None,
            col: None,
        })
    );
    assert_eq!(
        found[2].target,
        LinkTarget::File(FileTarget {
            path: PathBuf::from("/usr/bin"),
            line: None,
            col: None,
        })
    );

    // Prefix before colon (`error:src/links.rs:42`).
    let found = detect_mock("error:src/links.rs:42", &ctx, existing);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].span.start, found[0].span.end), (6, 20));
    assert_eq!(
        found[0].target,
        LinkTarget::File(FileTarget {
            path: PathBuf::from("/work/repo/src/links.rs"),
            line: Some(42),
            col: None,
        })
    );

    // Local `file://` URL detected; remote `file://` URL skipped.
    let found = detect_mock(
        "file:///etc/hosts file://remote-box/etc/hosts",
        &ctx,
        existing,
    );
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].span.start, found[0].span.end), (0, 16));

    // Web URL does NOT also match `/etc/hosts` inside its path!
    let found = detect_mock("https://example.com/etc/hosts", &ctx, existing);
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].target,
        LinkTarget::Url("https://example.com/etc/hosts".to_string())
    );

    // Prose, bare single-word `docs` (no `/` or `.`), comments `//etc/hosts`,
    // bare `/`, version numbers, and nonexistent paths are NOT matched.
    assert!(
        detect_mock(
            "see docs and //etc/hosts or / or v1.2.3 or read/write or missing/file.rs",
            &ctx,
            existing
        )
        .is_empty()
    );
}

#[test]
fn wide_cells_and_quoted_prose_keep_accurate_columns() {
    let ctx = mock_ctx(Some("/work/repo"), Some("/Users/me"));
    let existing: HashSet<PathBuf> = [PathBuf::from("/work/repo/src/links.rs")]
        .into_iter()
        .collect();
    let mut row = cells("中 \"see src/links.rs:7\"");
    row[0].width = 2;
    row.insert(
        1,
        Cell {
            width: 0,
            ..Default::default()
        },
    );
    let mut prober = ProbeCache::new(|p: &Path| existing.contains(&clean_path(p)), 64);
    let found = detect_links_in_row_with_prober(&row, &ctx, &mut prober);
    assert_eq!(found.len(), 1);
    assert_eq!(url_text(&row, found[0].span), "src/links.rs:7");
    assert_eq!(
        found[0].target,
        LinkTarget::File(FileTarget {
            path: PathBuf::from("/work/repo/src/links.rs"),
            line: Some(7),
            col: None,
        })
    );
}

#[test]
fn osc8_hint_view_filters_remote_and_disallowed_schemes() {
    let mut g = crate::grid::Grid::new(40, 1, crate::theme::Theme::default());
    g.set_hyperlink(Some("file:///etc/hosts"));
    for ch in "local".chars() {
        g.put_char(ch);
    }
    g.set_hyperlink(None);
    g.put_char(' ');
    g.set_hyperlink(Some("file://remote.example/etc/hosts"));
    for ch in "remote".chars() {
        g.put_char(ch);
    }
    g.set_hyperlink(None);
    g.put_char(' ');
    g.set_hyperlink(Some("javascript:alert(1)"));
    for ch in "evil".chars() {
        g.put_char(ch);
    }
    g.set_hyperlink(None);

    let ctx = mock_ctx(Some("/work"), Some("/Users/me"));
    let view = HintView::build_with_probe(&g, &ctx, |p| p == Path::new("/etc/hosts"));
    // Only the local existing file:// OSC 8 run is underlined.
    assert_eq!(view.rows[0], vec![(0, 4)]);

    // When `open_files = false`, even local file:// OSC 8 is hidden.
    let mut off = ctx;
    off.open_files = false;
    let view = HintView::build_with_probe(&g, &off, |p| p == Path::new("/etc/hosts"));
    assert!(view.rows[0].is_empty());
}

#[test]
fn real_fs_detection_hint_view_and_open_guards() {
    let dir = std::env::temp_dir().join(format!(
        "cometty-links-fs-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let sub = dir.join("src");
    std::fs::create_dir_all(&sub).unwrap();
    let file = sub.join("hello.rs");
    std::fs::write(&file, b"fn main() {}\n").unwrap();

    let dir_str = dir.to_str().unwrap();
    let file_uri = format!("file://localhost{}", file.to_str().unwrap());
    let local_host = crate::procinfo::hostname();
    let ctx = LinkContext {
        detect_urls: true,
        open_files: true,
        detect_paths: true,
        cwd: Some(dir_str),
        home: None,
        local_host: local_host.as_deref(),
        platform: platform(),
    };

    let line = format!("see src/hello.rs:1:4 and missing/nope.rs and {file_uri}");
    let row = cells(&line);
    let found = detect_links_in_row(&row, &ctx);
    assert_eq!(found.len(), 2);
    assert_eq!(
        found[0].target,
        LinkTarget::File(FileTarget {
            path: file.clone(),
            line: Some(1),
            col: Some(4),
        })
    );
    assert_eq!(
        found[1].target,
        LinkTarget::File(FileTarget {
            path: file.clone(),
            line: None,
            col: None,
        })
    );
    assert_eq!(
        detected_link_at(&row, 5, &ctx),
        Some(found[0].target.clone())
    );
    assert_eq!(detected_link_at(&row, 26, &ctx), None);

    // `HintView::build_with` uses the real filesystem probe cleanly.
    let mut g = crate::grid::Grid::new(line.chars().count() + 4, 1, crate::theme::Theme::default());
    for ch in line.chars() {
        g.put_char(ch);
    }
    let view = HintView::build_with(&g, &ctx);
    assert_eq!(view.rows[0].len(), 2);

    // `open_target` enforces `open_files = false` and missing-file checks
    // before spawning any external process.
    let disabled = LinksConfig {
        open_files: false,
        ..LinksConfig::default()
    };
    assert!(matches!(
        open_target(&found[0].target, &disabled),
        Err(OpenError::Rejected)
    ));
    let missing = LinkTarget::File(FileTarget {
        path: dir.join("does-not-exist.rs"),
        line: None,
        col: None,
    });
    assert!(matches!(
        open_target(&missing, &LinksConfig::default()),
        Err(OpenError::NotFound)
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

/// Assert that `HintView` and click resolution (`hyperlink_id_at` +
/// `detected_link_at_in_grid_with_probe`) agree on every visible cell.
fn assert_hint_and_click_parity(grid: &Grid, ctx: &LinkContext<'_>, existing: &HashSet<PathBuf>) {
    let view = HintView::build_with_probe(grid, ctx, |p| existing.contains(&clean_path(p)));
    let base = grid.scrollback_len().saturating_sub(grid.scroll_offset());
    for view_row in 0..grid.rows() {
        let global = base + view_row;
        for col in 0..grid.cols() {
            let hinted = view.hit(view_row, col, 1);
            let clicked = if let Some(id) = grid.hyperlink_id_at(global, col) {
                grid.hyperlink_uri(id).and_then(|uri| {
                    let mut prober = ProbeCache::new(
                        |p: &Path| existing.contains(&clean_path(p)),
                        MAX_PATH_PROBES,
                    );
                    resolve_osc8_uri_with_prober(uri, ctx, &mut prober)
                })
            } else {
                detected_link_at_in_grid_with_probe(grid, global, col, ctx, |p| {
                    existing.contains(&clean_path(p))
                })
            };
            assert_eq!(
                hinted,
                clicked.is_some(),
                "parity mismatch at view_row={view_row} (global={global}), col={col}: hinted={hinted}, clicked={clicked:?}"
            );
        }
    }
}

#[test]
fn soft_wrapped_multiline_urls_paths_wide_pad_and_viewport_edges() {
    let existing: HashSet<PathBuf> = [
        "/work/repo/src/renderer/background.rs",
        "/Users/me/My Very Long Notes.md",
        "/Users/me/project/src/main.rs",
        "/work/repo/src/中文/file.rs",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    let ctx = mock_ctx(Some("/work/repo"), Some("/Users/me"));
    let probe = |p: &Path| existing.contains(&clean_path(p));

    // 1. 3-line soft-wrapped URL with trailing punctuation, balanced parens,
    //    and a second URL on the same logical line.
    let mut t = crate::term::Terminal::new(24, 5, crate::theme::Theme::default());
    t.feed(
        b"see (https://en.wikipedia.org/wiki/Rust_(language)). and www.example.com/wrapped/url\r\n",
    );
    let wiki = Some(LinkTarget::Url(
        "https://en.wikipedia.org/wiki/Rust_(language)".to_string(),
    ));
    let www = Some(LinkTarget::Url(
        "https://www.example.com/wrapped/url".to_string(),
    ));
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 0, 5, &ctx, probe),
        wiki
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 1, 10, &ctx, probe),
        wiki
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 2, 1, &ctx, probe),
        wiki
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 2, 12, &ctx, probe),
        www
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 3, 5, &ctx, probe),
        www
    );
    assert_hint_and_click_parity(t.grid(), &ctx, &existing);

    // 2. Soft-wrapped local paths: :line:col, (line,col), quoted with spaces,
    //    --flag=, git diff b/, and file://.
    let mut t = crate::term::Terminal::new(20, 12, crate::theme::Theme::default());
    t.feed(b"--> src/renderer/background.rs:315:10:\r\n");
    t.feed(b"File \"/Users/me/My Very Long Notes.md\", line 1\r\n");
    t.feed(b"--cfg=b/src/renderer/background.rs(12,4)\r\n");
    t.feed(b"file:///Users/me/project/src/main.rs#L42\r\n");
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 1, 3, &ctx, probe),
        Some(LinkTarget::File(FileTarget {
            path: PathBuf::from("/work/repo/src/renderer/background.rs"),
            line: Some(315),
            col: Some(10),
        }))
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 3, 2, &ctx, probe),
        Some(LinkTarget::File(FileTarget {
            path: PathBuf::from("/Users/me/My Very Long Notes.md"),
            line: None,
            col: None,
        }))
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 6, 4, &ctx, probe),
        Some(LinkTarget::File(FileTarget {
            path: PathBuf::from("/work/repo/src/renderer/background.rs"),
            line: Some(12),
            col: Some(4),
        }))
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 8, 5, &ctx, probe),
        Some(LinkTarget::File(FileTarget {
            path: PathBuf::from("/Users/me/project/src/main.rs"),
            line: Some(42),
            col: None,
        }))
    );
    assert_hint_and_click_parity(t.grid(), &ctx, &existing);

    // 3. Wide-char margin wrap (`RowWrap::WidePad`): 13 ASCII + wide `中` in 14 cols.
    //    Col 13 is synthetic padding and must not inject a space or underline.
    let mut t = crate::term::Terminal::new(14, 4, crate::theme::Theme::default());
    t.feed("https://a.b/x中/z\r\n".as_bytes());
    assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::WidePad);
    let wide_url = Some(LinkTarget::Url("https://a.b/x中/z".to_string()));
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 0, 0, &ctx, probe),
        wide_url
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 0, 12, &ctx, probe),
        wide_url
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 0, 13, &ctx, probe),
        None,
        "WidePad synthetic margin cell is not part of the link"
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 1, 0, &ctx, probe),
        wide_url
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 1, 1, &ctx, probe),
        wide_url,
        "wide continuation cell resolves to lead"
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 1, 3, &ctx, probe),
        wide_url
    );
    assert_hint_and_click_parity(t.grid(), &ctx, &existing);

    // 4. Multi-line URL straddling BOTH top and bottom of a scrolled 2-row viewport.
    let mut t = crate::term::Terminal::new(10, 2, crate::theme::Theme::default());
    t.feed(b"head\r\nhttps://example.com/top-mid-bot-end\r\ntail1\r\ntail2\r\n");
    // Global rows: 0="head", 1..=4 = 4-row URL, 5="tail1", 6="tail2", 7=""
    // Scroll so viewport shows global rows 2 and 3 (middle two rows of the URL!).
    let sb = t.grid().scrollback_len();
    t.scroll_to_offset(sb - 2);
    let full = Some(LinkTarget::Url(
        "https://example.com/top-mid-bot-end".to_string(),
    ));
    let view = HintView::build_with_probe(t.grid(), &ctx, probe);
    assert_eq!(view.rows[0], vec![(0, 9)]);
    assert_eq!(view.rows[1], vec![(0, 9)]);
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 2, 4, &ctx, probe),
        full
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 3, 4, &ctx, probe),
        full
    );
    assert_hint_and_click_parity(t.grid(), &ctx, &existing);
}

#[test]
fn alt_screen_never_joins_with_main_scrollback() {
    let mut t = crate::term::Terminal::new(16, 2, crate::theme::Theme::default());
    // Fill main scrollback so its last row is soft-wrapped.
    t.feed(b"https://main.example/wrapped-part\r\n\r\n");
    t.feed(b"\x1b[?1049h\x1b[Hcontinued-on-alt");
    assert!(t.is_alt());
    let ctx = LinkContext::web_only(true);
    let alt_row0 = t.grid().scrollback_len();
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), alt_row0, 2, &ctx, |_| false),
        None
    );
    assert!(HintView::build(t.grid(), true).rows[0].is_empty());
}

#[test]
fn box_borders_delimit_links_and_tmux_splits_wrap_independently() {
    let existing: HashSet<PathBuf> = [PathBuf::from("/work/repo/src/renderer/background.rs")]
        .into_iter()
        .collect();
    let ctx = mock_ctx(Some("/work/repo"), Some("/Users/me"));
    let probe = |p: &Path| existing.contains(&clean_path(p));

    // 1. Single-line URL stops before box-drawing border `│`.
    let row = cells("https://a.b/x│other_pane");
    assert_eq!(
        detected_url_at(&row, 2).as_deref(),
        Some("https://a.b/x"),
        "box border must never bleed into URL"
    );

    // 2. tmux alt-screen 2-pane vertical split (`│` at col 29) drawn with CUP
    //    (RowWrap::None): left pane wraps rows 0->1, right pane wraps rows 1->2.
    let mut t = crate::term::Terminal::new(60, 4, crate::theme::Theme::default());
    t.feed(b"\x1b[?1049h");
    t.feed("\x1b[1;1Hhttps://left.example.com/aaaa│other pane text               ".as_bytes());
    t.feed("\x1b[2;1Hbbbb/path                    │https://right.example.com/cccc".as_bytes());
    t.feed("\x1b[3;1Hdone                         │dddd/end                      ".as_bytes());
    t.feed("\x1b[4;1Hsee src/renderer/backgro     │plain                         ".as_bytes());

    let base = t.grid().scrollback_len();
    let left_url = Some(LinkTarget::Url(
        "https://left.example.com/aaaabbbb/path".to_string(),
    ));
    let right_url = Some(LinkTarget::Url(
        "https://right.example.com/ccccdddd/end".to_string(),
    ));
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base, 5, &ctx, probe),
        left_url
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 1, 3, &ctx, probe),
        left_url
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 1, 35, &ctx, probe),
        right_url
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 2, 32, &ctx, probe),
        right_url
    );
    // Border column itself is never clickable.
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base, 29, &ctx, probe),
        None
    );
    assert_hint_and_click_parity(t.grid(), &ctx, &existing);

    // 3. tmux single-pane full-width 3-line CUP redraw (RowWrap::None) + split `ht`+`tps://`.
    let mut t = crate::term::Terminal::new(20, 5, crate::theme::Theme::default());
    t.feed(b"\x1b[?1049h");
    t.feed(b"\x1b[1;1Hhttps://example.com/");
    t.feed(b"\x1b[2;1Haaaaaaaaaaaaaaaaaaaa");
    t.feed(b"\x1b[3;1Hbbbb/end done       ");
    t.feed(b"\x1b[4;1Hsee prefix split: ht");
    t.feed(b"\x1b[5;1Htps://split.test/ok ");
    let base = t.grid().scrollback_len();
    let three_line = Some(LinkTarget::Url(
        "https://example.com/aaaaaaaaaaaaaaaaaaaabbbb/end".to_string(),
    ));
    for (r, c) in [(0, 2), (1, 10), (2, 5)] {
        assert_eq!(
            detected_link_at_in_grid_with_probe(t.grid(), base + r, c, &ctx, probe),
            three_line
        );
    }
    let split_url = Some(LinkTarget::Url("https://split.test/ok".to_string()));
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 3, 18, &ctx, probe),
        split_url
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 4, 4, &ctx, probe),
        split_url
    );
    assert_hint_and_click_parity(t.grid(), &ctx, &existing);
}

#[test]
fn opencode_cards_boxes_scrollbars_and_indented_markdown_wrap_links() {
    let existing: HashSet<PathBuf> = [PathBuf::from("/work/repo/src/renderer/background.rs")]
        .into_iter()
        .collect();
    let ctx = mock_ctx(Some("/work/repo"), Some("/Users/me"));
    let probe = |p: &Path| existing.contains(&clean_path(p));

    // 1. Box with 1-space inner padding (`│ ... │`) + local path with :line:col.
    let mut t = crate::term::Terminal::new(34, 4, crate::theme::Theme::default());
    t.feed(b"\x1b[?1049h");
    t.feed("\x1b[1;1H│ https://example.com/boxed/lo │  ".as_bytes());
    t.feed("\x1b[2;1H│ ng/link?a=1&b=2              │  ".as_bytes());
    t.feed("\x1b[3;1H│ See src/renderer/background. │  ".as_bytes());
    t.feed("\x1b[4;1H│ rs:42:5                      │  ".as_bytes());
    let base = t.grid().scrollback_len();
    let boxed_url = Some(LinkTarget::Url(
        "https://example.com/boxed/long/link?a=1&b=2".to_string(),
    ));
    let boxed_file = Some(LinkTarget::File(FileTarget {
        path: PathBuf::from("/work/repo/src/renderer/background.rs"),
        line: Some(42),
        col: Some(5),
    }));
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base, 5, &ctx, probe),
        boxed_url
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 1, 4, &ctx, probe),
        boxed_url
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 2, 10, &ctx, probe),
        boxed_file
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 3, 4, &ctx, probe),
        boxed_file
    );
    assert_hint_and_click_parity(t.grid(), &ctx, &existing);

    // 2. opencode-style colored card (`  ┃  ...  ` with bg=card) next to a sidebar (bg=sidebar).
    let mut t = crate::term::Terminal::new(60, 4, crate::theme::Theme::default());
    t.feed(b"\x1b[?1049h");
    // Cols 0..2 default, 2..42 card bg (`┃  ...  `), 42..44 default, 44..60 sidebar bg.
    t.feed(
        "\x1b[1;1H  \x1b[48;5;236m┃  See https://github.com/org/repo/pul  \x1b[0m  \x1b[48;5;234m Sidebar        \x1b[0m"
            .as_bytes(),
    );
    t.feed(
        "\x1b[2;1H  \x1b[48;5;236m┃  l/12345/files?w=1                    \x1b[0m  \x1b[48;5;234m Session 1      \x1b[0m"
            .as_bytes(),
    );
    // 3. Alt-screen indented markdown + right-edge scrollbar glyph on row 3 only.
    t.feed("\x1b[3;1H  - https://github.com/jjunac/cometty/compare/main...fix-m █".as_bytes());
    t.feed("\x1b[4;1H    ultiline-link-click?expand=1                            ".as_bytes());
    let base = t.grid().scrollback_len();
    let card_url = Some(LinkTarget::Url(
        "https://github.com/org/repo/pull/12345/files?w=1".to_string(),
    ));
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base, 12, &ctx, probe),
        card_url
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 1, 7, &ctx, probe),
        card_url
    );
    let md_url = Some(LinkTarget::Url(
        "https://github.com/jjunac/cometty/compare/main...fix-multiline-link-click?expand=1"
            .to_string(),
    ));
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 2, 10, &ctx, probe),
        md_url
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 3, 6, &ctx, probe),
        md_url
    );
    assert_hint_and_click_parity(t.grid(), &ctx, &existing);
}

#[test]
fn osc8_multiline_links_and_anti_false_positive_guards() {
    let existing: HashSet<PathBuf> = [PathBuf::from("/etc/hosts")].into_iter().collect();
    let ctx = mock_ctx(Some("/work"), Some("/Users/me"));
    let probe = |p: &Path| existing.contains(&clean_path(p));

    // 1. Multi-line OSC 8 (both soft-wrapped and explicit CRLF) resolves on every row.
    let mut t = crate::term::Terminal::new(16, 4, crate::theme::Theme::default());
    t.feed(b"\x1b]8;id=1;https://osc8.example/full\x1b\\wrapped osc8 link text\r\nexplicit line 2\x1b]8;;\x1b\\");
    let base = t.grid().scrollback_len();
    for (r, c) in [(0, 2), (1, 2), (2, 2)] {
        let id = t.grid().hyperlink_id_at(base + r, c).expect("OSC 8 id");
        assert_eq!(
            t.grid().hyperlink_uri(id),
            Some("https://osc8.example/full")
        );
    }
    assert_hint_and_click_parity(t.grid(), &ctx, &existing);

    // 2. Primary screen exact-width URL followed by hard CRLF does NOT join next row.
    let mut t = crate::term::Terminal::new(20, 3, crate::theme::Theme::default());
    t.feed(b"https://example.com/\r\nnext_word");
    assert_eq!(t.grid().global_line(0).unwrap().wrap(), RowWrap::None);
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 0, 5, &ctx, probe),
        Some(LinkTarget::Url("https://example.com/".to_string()))
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), 1, 2, &ctx, probe),
        None
    );
    assert_hint_and_click_parity(t.grid(), &ctx, &existing);

    // 3. Alt-screen guards:
    //    - Stacked exact-width URLs stay separate;
    //    - URL ending with `=` DOES join a nested `https://...` query param;
    //    - Prose ending at margin before `https://...` does not eat word boundary;
    //    - `(https://example.com/a)` at margin does not swallow `next`;
    //    - Failed speculative TUI path join (`/etc/hosts` + `notes`) falls back to `/etc/hosts`.
    let mut t = crate::term::Terminal::new(24, 11, crate::theme::Theme::default());
    t.feed(b"\x1b[?1049h");
    t.feed(b"\x1b[1;1Hhttps://one.example/aaaa");
    t.feed(b"\x1b[2;1Hhttps://two.example/bbbb");
    t.feed(b"\x1b[3;1H                        ");
    t.feed(b"\x1b[4;1Hhttps://auth.test/?next=");
    t.feed(b"\x1b[5;1Hhttps://app.test/cb     ");
    t.feed(b"\x1b[6;1Hprose ending at last col");
    t.feed(b"\x1b[7;1Hhttps://three.test/ok   ");
    t.feed(b"\x1b[8;1H(https://four.test/aaaa)");
    t.feed(b"\x1b[9;1Hnext sentence           ");
    t.feed(b"\x1b[10;1Hlook right at /etc/hosts");
    t.feed(b"\x1b[11;1Hnotes follow here       ");
    let base = t.grid().scrollback_len();
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base, 4, &ctx, probe),
        Some(LinkTarget::Url("https://one.example/aaaa".to_string()))
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 1, 4, &ctx, probe),
        Some(LinkTarget::Url("https://two.example/bbbb".to_string()))
    );
    let redirect = Some(LinkTarget::Url(
        "https://auth.test/?next=https://app.test/cb".to_string(),
    ));
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 3, 4, &ctx, probe),
        redirect
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 4, 4, &ctx, probe),
        redirect
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 6, 4, &ctx, probe),
        Some(LinkTarget::Url("https://three.test/ok".to_string()))
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 7, 4, &ctx, probe),
        Some(LinkTarget::Url("https://four.test/aaaa".to_string()))
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 8, 1, &ctx, probe),
        None
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 9, 16, &ctx, probe),
        Some(LinkTarget::File(FileTarget {
            path: PathBuf::from("/etc/hosts"),
            line: None,
            col: None,
        }))
    );
    assert_hint_and_click_parity(t.grid(), &ctx, &existing);

    // 4. Short URL inside a bordered box does NOT join next line.
    let mut t = crate::term::Terminal::new(40, 2, crate::theme::Theme::default());
    t.feed(b"\x1b[?1049h");
    t.feed("\x1b[1;1H│ https://short.test/a                 │".as_bytes());
    t.feed("\x1b[2;1H│ unrelated_line                       │".as_bytes());
    let base = t.grid().scrollback_len();
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base, 5, &ctx, probe),
        Some(LinkTarget::Url("https://short.test/a".to_string()))
    );
    assert_eq!(
        detected_link_at_in_grid_with_probe(t.grid(), base + 1, 5, &ctx, probe),
        None
    );
    assert_hint_and_click_parity(t.grid(), &ctx, &existing);
}
