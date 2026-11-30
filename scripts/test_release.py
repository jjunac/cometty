#!/usr/bin/env python3
"""Unit tests for scripts/release.py (stdlib only, headless-safe)."""
from __future__ import annotations

from pathlib import Path
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest

try:
    import pty
    import termios
except ImportError:
    pty = None  # type: ignore[assignment]
    termios = None  # type: ignore[assignment]

sys.path.insert(0, str(Path(__file__).resolve().parent))
import release  # noqa: E402


class VersionTests(unittest.TestCase):
    def test_parse_version_matches_updater_rules(self) -> None:
        self.assertEqual(release.parse_version("0.2.0"), (0, 2, 0))
        self.assertEqual(release.parse_version("10.0.1"), (10, 0, 1))
        for bad in (
            "01.2.3",
            "0.02.0",
            "1.2.03",
            "v1.2.3",
            "1.2",
            "1.2.3-rc.1",
            "1.2.3+meta",
            "1.2.3 ",
            "",
        ):
            self.assertIsNone(release.parse_version(bad), bad)

    def test_parse_tag(self) -> None:
        self.assertEqual(release.parse_tag("v0.3.0"), (0, 3, 0))
        self.assertIsNone(release.parse_tag("0.3.0"))
        self.assertIsNone(release.parse_tag("v0.03.0"))
        self.assertIsNone(release.parse_tag("v0.3.0-rc1"))

    def test_bump_version(self) -> None:
        self.assertEqual(release.bump_version((0, 2, 0), "patch"), (0, 2, 1))
        self.assertEqual(release.bump_version((0, 2, 4), "minor"), (0, 3, 0))
        self.assertEqual(release.bump_version((0, 2, 4), "major"), (1, 0, 0))

    def test_select_previous_tag_uses_numeric_semver_order(self) -> None:
        tags = ["v0.1.0", "v0.2.0", "v0.10.0", "v0.9.0", "v0.10.0-rc1", "notes"]
        self.assertEqual(release.select_previous_tag(tags), "v0.10.0")
        self.assertEqual(
            release.select_previous_tag(tags, exclude_tag="v0.10.0"),
            "v0.9.0",
        )
        self.assertEqual(
            release.select_previous_tag(tags, max_version=(0, 9, 0)),
            "v0.2.0",
        )
        self.assertIsNone(
            release.select_previous_tag(["v0.1.0"], exclude_tag="v0.1.0")
        )


class CargoFileTests(unittest.TestCase):
    SAMPLE_TOML = """\
[package]
name = "cometty"
version = "0.2.0"
edition = "2024"

[dependencies]
# Keep version line inside dependencies untouched
cosmic-text = { version = "0.19", features = ["shape-run-cache"] }

[other]
version = "9.9.9"
"""

    def test_read_and_replace_package_version_only(self) -> None:
        self.assertEqual(release.read_cargo_version(self.SAMPLE_TOML), "0.2.0")
        updated = release.replace_cargo_version(self.SAMPLE_TOML, "0.3.0")
        self.assertEqual(release.read_cargo_version(updated), "0.3.0")
        self.assertIn('version = "9.9.9"', updated)
        self.assertIn('version = "0.19"', updated)

    def test_read_lock_version(self) -> None:
        lock = """\
[[package]]
name = "anyhow"
version = "1.0.100"

[[package]]
name = "cometty"
version = "0.3.0"
dependencies = []
"""
        self.assertEqual(release.read_lock_version(lock), "0.3.0")
        self.assertIsNone(release.read_lock_version(lock, package="missing"))


class RepoUrlTests(unittest.TestCase):
    def test_normalize_repo_url(self) -> None:
        cases = {
            "https://github.com/jjunac/cometty.git": "https://github.com/jjunac/cometty",
            "https://github.com/jjunac/cometty/": "https://github.com/jjunac/cometty",
            "git@github.com:jjunac/cometty.git": "https://github.com/jjunac/cometty",
            "ssh://git@github.com/jjunac/cometty.git": "https://github.com/jjunac/cometty",
        }
        for raw, expected in cases.items():
            self.assertEqual(release.normalize_repo_url(raw), expected)
        self.assertIsNone(release.normalize_repo_url("/local/path/repo"))


class ChangelogTests(unittest.TestCase):
    def _commit(
        self, subject: str, body: str = "", sha: str = "abcdef1234567"
    ) -> release.Commit:
        return release.parse_commit(sha, sha[:7], subject, body)

    def test_parse_git_log_and_filter_release_commits(self) -> None:
        raw = (
            "1111111aaaa\x1f1111111\x1fchore: release v0.2.0\x1f\x1e"
            "2222222bbbb\x1f2222222\x1ffeat(links): open local paths\x1f\x1e"
            "3333333cccc\x1f3333333\x1fmem: pack scrollback rows\x1fbody line\n\x1e"
        )
        commits = release.parse_git_log(raw)
        self.assertEqual(len(commits), 3)
        self.assertTrue(commits[0].is_release_commit)
        self.assertEqual(commits[1].kind, "feat")
        self.assertEqual(commits[1].scope, "links")
        self.assertEqual(commits[2].kind, "mem")

    def test_suggest_bump_rules(self) -> None:
        fix_only = [self._commit("fix: jitter"), self._commit("perf: faster")]
        self.assertEqual(release.suggest_bump((0, 2, 0), fix_only)[0], "patch")

        with_feat = [self._commit("feat: file links"), self._commit("fix: bug")]
        self.assertEqual(release.suggest_bump((0, 2, 0), with_feat)[0], "minor")

        breaking = [self._commit("feat!: drop old config format")]
        # On 0.x.y breaking suggests minor; on >=1.0.0 it suggests major.
        self.assertEqual(release.suggest_bump((0, 2, 0), breaking)[0], "minor")
        self.assertEqual(release.suggest_bump((1, 2, 0), breaking)[0], "major")

        breaking_footer = [
            self._commit(
                "refactor: rename setting",
                body="BREAKING CHANGE: old key removed",
            )
        ]
        self.assertEqual(
            release.suggest_bump((1, 0, 0), breaking_footer)[0], "major"
        )

    def test_render_changelog_sections_and_collapsed_maintenance(self) -> None:
        commits = [
            self._commit("chore: release v0.3.0", sha="0000000111111"),
            self._commit(
                "feat(links): open file:// links",
                sha="1111111aaaaaa",
            ),
            self._commit("fix: SGR mouse release", sha="2222222bbbbbb"),
            self._commit("revert: broken toggle", sha="3333333cccccc"),
            self._commit("perf: retain cell geometry", sha="4444444dddddd"),
            self._commit("mem: compact scrollback", sha="5555555eeeeee"),
            self._commit("docs: update development guide", sha="6666666ffffff"),
            self._commit("build(ci): cache rust targets", sha="7777777000000"),
            self._commit("misc tweak without prefix", sha="8888888111111"),
            self._commit(
                "feat!: change default title format", sha="9999999222222"
            ),
            self._commit(
                "feat(config): new schema",
                body="Details.\n\nBREAKING CHANGE: remove legacy key",
                sha="aaaaaaa333333",
            ),
        ]
        md = release.render_changelog(
            commits,
            prev_tag="v0.2.0",
            target_ref="v0.3.0",
            repo_url="https://github.com/jjunac/cometty",
        )
        self.assertNotIn("release v0.3.0", md)
        self.assertIn("### Breaking Changes\n\n", md)
        self.assertIn("- change default title format (9999999)", md)
        self.assertIn("- **config:** remove legacy key (aaaaaaa)", md)
        # `!` without separate footer is not duplicated under Features; footer is.
        feat_section = md.split("### Features\n\n", 1)[1].split("\n\n### ", 1)[0]
        self.assertNotIn("9999999", feat_section)
        self.assertIn("- **links:** open file:// links (1111111)", feat_section)
        self.assertIn("- **config:** new schema (aaaaaaa)", feat_section)
        self.assertIn("- SGR mouse release (2222222)", md)
        self.assertIn("- Revert: broken toggle (3333333)", md)
        self.assertIn("### Performance & Memory\n\n", md)
        self.assertIn("- retain cell geometry (4444444)", md)
        self.assertIn("- compact scrollback (5555555)", md)
        self.assertIn("### Other Changes\n\n- misc tweak without prefix (8888888)", md)
        self.assertIn(
            "<details>\n<summary>Maintenance</summary>\n\n"
            "- **docs:** update development guide (6666666)\n"
            "- **build(ci):** cache rust targets (7777777)\n\n"
            "</details>",
            md,
        )
        self.assertTrue(
            md.endswith(
                "**Full Changelog**: "
                "https://github.com/jjunac/cometty/compare/v0.2.0...v0.3.0\n"
            )
        )

    def test_extract_tag_notes_ignores_lightweight_and_single_line_tags(self) -> None:
        self.assertIsNone(release.extract_tag_notes("commit", "commit body"))
        self.assertIsNone(release.extract_tag_notes("tag", "   \n"))
        self.assertEqual(
            release.extract_tag_notes("tag", "\n### Features\n\n- hi\n"),
            "### Features\n\n- hi\n",
        )


class GitTagIntegrationTests(unittest.TestCase):
    """Exercise annotated vs lightweight tag extraction against a temp git repo."""

    def test_annotated_and_lightweight_tag_notes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            env = {
                "GIT_AUTHOR_NAME": "Test",
                "GIT_AUTHOR_EMAIL": "test@example.com",
                "GIT_COMMITTER_NAME": "Test",
                "GIT_COMMITTER_EMAIL": "test@example.com",
            }

            def git(*args: str) -> str:
                return subprocess.run(
                    ["git", *args],
                    cwd=str(repo),
                    env={**dict(release.os.environ), **env},
                    text=True,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    check=True,
                ).stdout

            git("init", "-q")
            (repo / "a.txt").write_text("1\n", encoding="utf-8")
            git("add", "a.txt")
            git("commit", "-q", "-m", "feat: first\n\ncommit body text")
            git("tag", "v0.1.0")  # lightweight tag

            (repo / "a.txt").write_text("2\n", encoding="utf-8")
            git("add", "a.txt")
            git("commit", "-q", "-m", "fix: second")
            msg = release.format_tag_message("v0.1.1", "### Bug Fixes\n\n- custom\n")
            msg_file = repo / "tag-msg.txt"
            msg_file.write_text(msg, encoding="utf-8")
            # Even if a user configures strip cleanup, --cleanup=verbatim keeps
            # Markdown headings starting with '#'.
            git("config", "commit.cleanup", "strip")
            git("tag", "-a", "--cleanup=verbatim", "v0.1.1", "-F", str(msg_file))
            msg_file.unlink()

            orig_root = release.ROOT
            try:
                release.ROOT = repo
                # Lightweight tag must NOT return the commit body as release notes.
                self.assertIsNone(release.read_tag_notes("v0.1.0"))
                # Annotated tag returns its body verbatim including '#' headings.
                self.assertEqual(
                    release.read_tag_notes("v0.1.1"),
                    "### Bug Fixes\n\n- custom\n",
                )
            finally:
                release.ROOT = orig_root


class MarkdownRendererTests(unittest.TestCase):
    SAMPLE_MD = """\
### Breaking Changes

- **config:** remove legacy `old_key` (1111111)

### Features

- support `file://` links and **local paths** on Cmd/Ctrl+click with safety guardrails (6d8d5aa)
- see [guide](https://example.com/guide) and *italic* text

<details>
<summary>Maintenance</summary>

- **build:** fix CI (17a71c5)

</details>

> Note: keep backups handy.

**Full Changelog**: https://github.com/jjunac/cometty/compare/v0.2.0...v0.3.0
"""

    def test_ansi_renderer_styles_headings_details_inline_and_links(self) -> None:
        palette = release.Palette(enabled=True)
        lines = release.render_markdown_ansi(self.SAMPLE_MD, palette, width=72)
        joined = "\n".join(lines)
        plain = release.ANSI_ESCAPE_RE.sub("", joined)

        # Raw HTML details/summary tags and Markdown ### prefixes are gone.
        self.assertNotIn("<details>", plain)
        self.assertNotIn("</details>", plain)
        self.assertNotIn("<summary>", plain)
        self.assertNotIn("### ", plain)

        # Sections, bullets, details summary, blockquote, and compare URL render.
        self.assertIn("Breaking Changes", plain)
        self.assertIn("Features", plain)
        self.assertIn("• config: remove legacy old_key (1111111)", plain)
        self.assertIn("▸ Maintenance (collapsed on GitHub)", plain)
        self.assertIn("  • build: fix CI (17a71c5)", plain)
        self.assertIn("▎ Note: keep backups handy.", plain)
        self.assertIn("https://github.com/jjunac/cometty/compare/v0.2.0...v0.3.0", plain)

        # Breaking Changes heading uses red; inline code uses cyan; URL underlined.
        self.assertIn("\033[1m\033[31mBreaking Changes\033[0m", joined)
        self.assertIn("\033[36mfile://\033[39m", joined)
        self.assertIn("\033[4m\033[34mhttps://github.com/jjunac/cometty/compare/v0.2.0...v0.3.0", joined)
        self.assertIn("\033[2m(6d8d5aa)\033[22m", joined)

    def test_plain_palette_emits_no_ansi_escapes(self) -> None:
        palette = release.Palette(enabled=False)
        lines = release.render_markdown_ansi(self.SAMPLE_MD, palette, width=60)
        card = release.render_card("Release Notes · v0.3.0", lines, palette, width=66)
        self.assertNotIn("\033[", card)
        self.assertIn("╭─ Release Notes · v0.3.0", card)
        self.assertIn("• config: remove legacy `old_key` (1111111)", card)

    def test_wrapping_preserves_open_sgr_across_lines_without_breaking_urls(self) -> None:
        palette = release.Palette(enabled=True)
        md = (
            "- **this is a deliberately long bold sentence that must wrap cleanly across lines**\n"
            "- https://github.com/jjunac/cometty/compare/v0.2.0...v0.3.0\n"
        )
        lines = release.render_markdown_ansi(md, palette, width=36)
        # Bold wraps onto multiple lines: first line closes SGR, next reopens bold.
        bold_lines = [line for line in lines if "this is" in line or "wrap" in line]
        self.assertGreaterEqual(len(bold_lines), 2)
        self.assertTrue(bold_lines[0].endswith("\033[0m"))
        self.assertIn("\033[1m", bold_lines[1])
        # Long URL stays unbroken on a single line.
        url_lines = [
            release.ANSI_ESCAPE_RE.sub("", line)
            for line in lines
            if "https://github.com/" in line
        ]
        self.assertEqual(len(url_lines), 1)
        self.assertIn(
            "https://github.com/jjunac/cometty/compare/v0.2.0...v0.3.0",
            url_lines[0],
        )


class VersionPickerTests(unittest.TestCase):
    @staticmethod
    def _validator(
        current: tuple[int, int, int] = (0, 2, 0),
        existing_tags: set[str] | None = None,
    ):
        tags = existing_tags or set()

        def validate(candidate: str) -> str | None:
            parsed = release.parse_version(candidate)
            if parsed is None:
                return f"version must be canonical X.Y.Z without leading zeros: {candidate}"
            if parsed <= current:
                return f"new version {candidate} must be greater than {release.format_version(current)}"
            if f"v{candidate}" in tags:
                return f"tag already exists locally: v{candidate}"
            return None

        return validate

    @staticmethod
    def _decode_stream(data: bytes) -> list[release.Key]:
        idx = 0

        def read_byte() -> bytes:
            nonlocal idx
            if idx >= len(data):
                return b""
            b = data[idx : idx + 1]
            idx += 1
            return b

        def has_more(_timeout: float) -> bool:
            return idx < len(data)

        keys: list[release.Key] = []
        while idx < len(data):
            keys.append(release.decode_key(read_byte, has_more))
        return keys

    def test_build_version_options_and_preselection(self) -> None:
        validate = self._validator((0, 2, 0), existing_tags={"v0.3.0"})
        options, idx = release.build_version_options(
            (0, 2, 0), "minor", "auto: minor", validate
        )
        self.assertEqual(idx, 1)
        self.assertEqual(
            [(o.kind, o.version, o.badge) for o in options],
            [
                ("major", "1.0.0", None),
                ("minor", "0.3.0", "auto: minor"),
                ("patch", "0.2.1", None),
                ("other", None, None),
            ],
        )
        self.assertIsNone(options[0].unavailable)
        self.assertIn("tag already exists", options[1].unavailable or "")

        _, major_idx = release.build_version_options(
            (1, 0, 0), "major", "--bump major", self._validator((1, 0, 0))
        )
        _, patch_idx = release.build_version_options(
            (1, 0, 0), "patch", "auto: patch", self._validator((1, 0, 0))
        )
        self.assertEqual(major_idx, 0)
        self.assertEqual(patch_idx, 2)

    def test_decode_key_sequences(self) -> None:
        self.assertEqual(
            self._decode_stream(
                b"\x1b[A\x1b[B\x1b[C\x1b[D\x1b[1;2A\x1bOA\x1bOB\x1bOC\x1bOD"
            ),
            ["UP", "DOWN", "RIGHT", "LEFT", "UP", "UP", "DOWN", "RIGHT", "LEFT"],
        )
        self.assertEqual(
            self._decode_stream(b"\x1b[H\x1b[F\x1b[1~\x1b[4~\x1b[3~\x1b[5~\x1b[<0;10;5M"),
            ["HOME", "END", "HOME", "END", "DELETE", "IGNORE", "IGNORE"],
        )
        self.assertEqual(
            self._decode_stream(b"\x1b\x7f\x15\x01\x05\x7f\x08\r\n\x03\x04"),
            [
                "CLEAR",
                "CLEAR",
                "HOME",
                "END",
                "BACKSPACE",
                "BACKSPACE",
                "ENTER",
                "ENTER",
                "SIGINT",
                "EOF",
            ],
        )
        # Bare ESC when no trailing byte arrives.
        self.assertEqual(self._decode_stream(b"\x1b"), ["ESC"])
        # Printable ASCII plus UTF-8 multibyte drained cleanly.
        self.assertEqual(
            self._decode_stream(b"1.2\xc3\xa93"),
            [("CHAR", "1"), ("CHAR", "."), ("CHAR", "2"), "IGNORE", ("CHAR", "3")],
        )

    def test_picker_navigation_shortcuts_and_abort(self) -> None:
        validate = self._validator((0, 2, 0))
        options, idx = release.build_version_options(
            (0, 2, 0), "minor", "auto: minor", validate
        )
        # Immediate Enter accepts the pre-selected suggestion.
        state = release.VersionPickerState(options=options, index=idx)
        self.assertEqual(state.handle_key("ENTER", validate), ("0.3.0", "minor"))

        # Arrow wrap-around and j/k/1-4 shortcuts on preset rows.
        state = release.VersionPickerState(options=options, index=0)
        state.handle_key("UP", validate)
        self.assertEqual(state.index, 3)  # wraps Major -> Other
        state.handle_key("DOWN", validate)
        self.assertEqual(state.index, 0)  # wraps Other -> Major
        state.handle_key(("CHAR", "j"), validate)
        self.assertEqual(state.index, 1)
        state.handle_key(("CHAR", "k"), validate)
        self.assertEqual(state.index, 0)
        state.handle_key(("CHAR", "3"), validate)
        self.assertEqual(state.index, 2)
        self.assertEqual(state.handle_key("ENTER", validate), ("0.2.1", "patch"))

        # Esc, EOF, and q (on preset row) abort cleanly; Ctrl-C raises KeyboardInterrupt.
        for abort_key in ("ESC", "EOF", ("CHAR", "q")):
            s = release.VersionPickerState(options=options, index=1)
            with self.assertRaises(release.ReleaseError):
                s.handle_key(abort_key, validate)
        with self.assertRaises(KeyboardInterrupt):
            release.VersionPickerState(options=options, index=1).handle_key(
                "SIGINT", validate
            )

    def test_picker_inline_other_editing_and_validation(self) -> None:
        validate = self._validator((0, 2, 0), existing_tags={"v0.3.0"})
        options, idx = release.build_version_options(
            (0, 2, 0), "minor", "auto: minor", validate
        )
        state = release.VersionPickerState(options=options, index=idx)

        # Confirming a colliding preset keeps the picker open and surfaces the error.
        self.assertIsNone(state.handle_key("ENTER", validate))
        self.assertIn("tag already exists", state.error or "")

        # Jump to row 4 via '4'; error clears.
        state.handle_key(("CHAR", "4"), validate)
        self.assertTrue(state.on_other)
        self.assertIsNone(state.error)

        # Empty Enter on Other asks for a version.
        self.assertIsNone(state.handle_key("ENTER", validate))
        self.assertIn("X.Y.Z", state.error or "")

        # On row 4, digits 1-4 and letters j/k/q insert into text rather than navigating.
        for ch in "1.2.34jq":
            state.handle_key(("CHAR", ch), validate)
        self.assertTrue(state.on_other)
        self.assertEqual(state.custom_text, "1.2.34jq")
        # Invalid string reports error on Enter.
        self.assertIsNone(state.handle_key("ENTER", validate))
        self.assertIn("canonical", state.error or "")

        # Edit in place with backspace, arrows, delete, home/end, and clear.
        state.handle_key("BACKSPACE", validate)
        state.handle_key("BACKSPACE", validate)
        self.assertEqual(state.custom_text, "1.2.34")
        state.handle_key("LEFT", validate)
        state.handle_key("DELETE", validate)
        self.assertEqual(state.custom_text, "1.2.3")
        state.handle_key("HOME", validate)
        state.handle_key("DELETE", validate)
        state.handle_key(("CHAR", "2"), validate)
        self.assertEqual(state.custom_text, "2.2.3")
        state.handle_key("END", validate)

        # Moving away and back preserves typed text.
        state.handle_key("UP", validate)
        self.assertEqual(state.index, 2)
        state.handle_key("DOWN", validate)
        self.assertEqual(state.index, 3)
        self.assertEqual(state.custom_text, "2.2.3")
        self.assertEqual(state.handle_key("ENTER", validate), ("2.2.3", "custom"))

        # Ctrl-U clears the inline field.
        state.handle_key("CLEAR", validate)
        self.assertEqual(state.custom_text, "")
        self.assertEqual(state.custom_cursor, 0)

    def test_picker_render_plain_colored_and_width_capped(self) -> None:
        validate = self._validator((0, 2, 0), existing_tags={"v0.3.0"})
        options, idx = release.build_version_options(
            (0, 2, 0), "minor", "auto: minor", validate
        )
        state = release.VersionPickerState(options=options, index=idx)

        plain_lines = state.render_lines(
            "0.2.0", release.Palette(enabled=False), max_width=80
        )
        joined_plain = "\n".join(plain_lines)
        self.assertNotIn("\033[", joined_plain)
        self.assertIn("▸ 2. Minor  0.3.0  (auto: minor)  (tag exists)", joined_plain)
        self.assertIn("4. Other: custom (X.Y.Z)", joined_plain)

        # Highlight Other with inline text, cursor in middle, and an error line.
        state.index = 3
        state.custom_text = "0.4.0"
        state.custom_cursor = 2
        state.error = "a deliberately long validation error message for truncation testing"
        color_lines = state.render_lines(
            "0.2.0", release.Palette(enabled=True), max_width=36
        )
        for line in color_lines:
            self.assertLessEqual(release._visible_len(line), 36)
        self.assertTrue(any("\033[7m" in line for line in color_lines))
        self.assertTrue(any("error:" in release.ANSI_ESCAPE_RE.sub("", line) for line in color_lines))

    def test_select_version_fallback(self) -> None:
        validate = self._validator((0, 2, 0))
        options, idx = release.build_version_options(
            (0, 2, 0), "minor", "auto: minor", validate
        )
        palette = release.Palette(enabled=False)

        def run_fallback(answers: list[str]) -> tuple[tuple[str, str], list[str]]:
            it = iter(answers)
            errors: list[str] = []
            res = release.select_version_fallback(
                "0.2.0",
                options,
                idx,
                palette,
                validate,
                input_fn=lambda _prompt: next(it),
                print_fn=lambda _line: None,
                error_fn=errors.append,
            )
            return res, errors

        self.assertEqual(run_fallback([""])[0], ("0.3.0", "minor"))
        self.assertEqual(run_fallback(["1"])[0], ("1.0.0", "major"))
        self.assertEqual(run_fallback(["3"])[0], ("0.2.1", "patch"))
        self.assertEqual(run_fallback(["4", "0.5.0"])[0], ("0.5.0", "custom"))
        self.assertEqual(run_fallback(["0.9.0"])[0], ("0.9.0", "custom"))
        res, errs = run_fallback(["bad", "0.1.0", "4", "", "0.4.0"])
        self.assertEqual(res, ("0.4.0", "custom"))
        self.assertEqual(len(errs), 2)

    @unittest.skipIf(pty is None or termios is None, "POSIX PTY required")
    def test_select_version_tty_on_real_pty(self) -> None:
        assert pty is not None and termios is not None
        validate = self._validator((0, 2, 0))
        options, idx = release.build_version_options(
            (0, 2, 0), "minor", "auto: minor", validate
        )
        palette = release.Palette(enabled=True)

        class FeedingStream(io.StringIO):
            def __init__(self, master_fd: int, chunks: list[bytes]) -> None:
                super().__init__()
                self._master_fd = master_fd
                self._chunks = list(chunks)

            def flush(self) -> None:
                super().flush()
                if self._chunks:
                    os.write(self._master_fd, self._chunks.pop(0))

        # Navigate Minor -> Patch -> Other, trigger empty-Other error (7 lines),
        # then type 0.9.0 (shrinks back to 6 lines) and press Enter.
        lflag_mask = termios.ICANON | termios.ECHO | termios.ISIG
        master_fd, slave_fd = pty.openpty()
        try:
            attrs_before = termios.tcgetattr(slave_fd)
            out = FeedingStream(
                master_fd,
                [b"\x1b[B", b"\x1b[B", b"\r", b"0", b".", b"9", b".", b"0", b"\r"],
            )
            result = release.select_version_tty(
                "0.2.0",
                options,
                idx,
                palette,
                validate,
                stdin_fd=slave_fd,
                out=out,
                width_fn=lambda: 80,
            )
            attrs_after = termios.tcgetattr(slave_fd)
            self.assertEqual(result, ("0.9.0", "custom"))
            self.assertEqual(attrs_before[3] & lflag_mask, attrs_after[3] & lflag_mask)
            self.assertEqual(attrs_before[6], attrs_after[6])
            rendered = out.getvalue()
            self.assertIn("\033[?25l", rendered)
            self.assertIn("\033[?25h", rendered)
            self.assertIn("enter a custom version", rendered)
            self.assertIn("\033[7A", rendered)
            self.assertIn("\033[6A\r\033[J", rendered)
        finally:
            os.close(master_fd)
            os.close(slave_fd)

        # Bare Esc aborts cleanly and still restores termios and cursor visibility.
        master_fd, slave_fd = pty.openpty()
        try:
            attrs_before = termios.tcgetattr(slave_fd)
            out = FeedingStream(master_fd, [b"\x1b"])
            with self.assertRaises(release.ReleaseError):
                release.select_version_tty(
                    "0.2.0",
                    options,
                    idx,
                    palette,
                    validate,
                    stdin_fd=slave_fd,
                    out=out,
                    width_fn=lambda: 80,
                )
            attrs_after = termios.tcgetattr(slave_fd)
            self.assertEqual(attrs_before[3] & lflag_mask, attrs_after[3] & lflag_mask)
            self.assertEqual(attrs_before[6], attrs_after[6])
            self.assertIn("\033[?25h", out.getvalue())
        finally:
            os.close(master_fd)
            os.close(slave_fd)


class ManifestTests(unittest.TestCase):
    def test_build_release_manifest_matches_updater_schema(self) -> None:
        manifest = release.build_release_manifest(
            version="0.3.4",
            archive_size=12_345_678,
            checksum_size=100,
            repo_url="https://github.com/jjunac/cometty/",
        )
        self.assertEqual(
            manifest,
            {
                "schema": 1,
                "version": "0.3.4",
                "page_url": "https://github.com/jjunac/cometty/releases/tag/v0.3.4",
                "assets": [
                    {
                        "name": "Cometty-0.3.4-macos-universal.zip",
                        "size": 12_345_678,
                        "url": "https://github.com/jjunac/cometty/releases/download/v0.3.4/Cometty-0.3.4-macos-universal.zip",
                    },
                    {
                        "name": "Cometty-0.3.4-macos-universal.zip.sha256",
                        "size": 100,
                        "url": "https://github.com/jjunac/cometty/releases/download/v0.3.4/Cometty-0.3.4-macos-universal.zip.sha256",
                    },
                ],
            },
        )

    def test_build_release_manifest_validates_inputs(self) -> None:
        with self.assertRaises(release.ReleaseError):
            release.build_release_manifest("v0.3.4", 10, 10, "https://github.com/jjunac/cometty")
        with self.assertRaises(release.ReleaseError):
            release.build_release_manifest("0.3.4", 10, 10, "http://github.com/jjunac/cometty")
        with self.assertRaises(release.ReleaseError):
            release.build_release_manifest("0.3.4", 0, 10, "https://github.com/jjunac/cometty")
        with self.assertRaises(release.ReleaseError):
            release.build_release_manifest(
                "0.3.4", release.ARCHIVE_CAP + 1, 10, "https://github.com/jjunac/cometty"
            )
        with self.assertRaises(release.ReleaseError):
            release.build_release_manifest("0.3.4", 10, 0, "https://github.com/jjunac/cometty")
        with self.assertRaises(release.ReleaseError):
            release.build_release_manifest(
                "0.3.4", 10, release.CHECKSUM_CAP + 1, "https://github.com/jjunac/cometty"
            )

    def test_run_manifest_cli_writes_file_with_exact_asset_sizes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp) / "dist"
            dist.mkdir()
            zip_bytes = b"PK\x03\x04fake-archive-payload"
            sha_bytes = (
                b"0" * 64 + b"  Cometty-0.3.4-macos-universal.zip\n"
            )
            (dist / "Cometty-0.3.4-macos-universal.zip").write_bytes(zip_bytes)
            (dist / "Cometty-0.3.4-macos-universal.zip.sha256").write_bytes(sha_bytes)
            out_path = dist / "latest.json"

            code = release.main(
                [
                    "manifest",
                    "--version",
                    "0.3.4",
                    "--dist-dir",
                    str(dist),
                    "--repo-url",
                    "https://github.com/jjunac/cometty",
                    "--output",
                    str(out_path),
                ]
            )
            self.assertEqual(code, 0)
            written = json.loads(out_path.read_text(encoding="utf-8"))
            self.assertEqual(written["schema"], 1)
            self.assertEqual(written["version"], "0.3.4")
            self.assertEqual(
                written["page_url"],
                "https://github.com/jjunac/cometty/releases/tag/v0.3.4",
            )
            self.assertEqual(written["assets"][0]["size"], len(zip_bytes))
            self.assertEqual(written["assets"][1]["size"], len(sha_bytes))

    def test_run_manifest_fails_when_asset_missing(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp) / "dist"
            dist.mkdir()
            (dist / "Cometty-0.3.4-macos-universal.zip").write_bytes(b"zip")
            with self.assertRaises(release.ReleaseError):
                release.run_manifest(
                    [
                        "--version",
                        "0.3.4",
                        "--dist-dir",
                        str(dist),
                        "--repo-url",
                        "https://github.com/jjunac/cometty",
                    ]
                )


    def test_manifest_matches_rust_updater_fixture_contract(self) -> None:
        fixture_path = release.ROOT / "src" / "update" / "testdata" / "latest.json"
        fixture = json.loads(fixture_path.read_text(encoding="utf-8"))
        generated = release.build_release_manifest(
            version=fixture["version"],
            archive_size=fixture["assets"][0]["size"],
            checksum_size=fixture["assets"][1]["size"],
            repo_url="https://github.com/jjunac/cometty",
        )
        self.assertEqual(generated["schema"], fixture["schema"])
        self.assertEqual(generated["version"], fixture["version"])
        self.assertEqual(generated["page_url"], fixture["page_url"])
        self.assertEqual(len(generated["assets"]), len(fixture["assets"]))
        for gen_asset, fix_asset in zip(generated["assets"], fixture["assets"]):
            for key in ("name", "size", "url"):
                self.assertEqual(gen_asset[key], fix_asset[key], key)


if __name__ == "__main__":
    unittest.main()
