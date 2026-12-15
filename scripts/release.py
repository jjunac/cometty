#!/usr/bin/env python3
"""Release the current branch, generate a changelog, or build `latest.json`.

Release usage:
  ./scripts/release.py [--bump auto|patch|minor|major] [--version X.Y.Z]
                       [--remote NAME] [--allow-branch] [--dry-run]
                       [--no-verify] [--no-github] [--maintainer ID]
                       [--yes] [--watch]

Changelog usage:
  ./scripts/release.py changelog [--from TAG] [--to REF] [--version X.Y.Z]
                                 [--from-tag TAG] [--remote NAME]
                                 [--repo-url URL] [--maintainer ID]
                                 [--no-github] [--output PATH] [--raw]
  ./scripts/release.py changelog --all-tags --output CHANGELOG.md

Manifest usage:
  ./scripts/release.py manifest --version X.Y.Z [--dist-dir PATH]
                                [--remote NAME] [--repo-url URL]
                                [--output PATH]

Defaults (release mode):
  --bump auto      pre-select patch/minor/major in the interactive version
                   picker from Conventional Commits since the last release tag
                   (arrow keys or 1-4 choose, 4 lets you type a custom version
                   inline, Enter accepts)
  --version X.Y.Z  release X.Y.Z without the version picker (with --yes when
                   stdin is not a terminal)
  --remote origin  remote the branch must match and the release is pushed to
  verify           run `make verify` before committing (Cargo.lock is still
                   refreshed via `cargo update --workspace --offline`;
                   --no-verify only skips the test/lint gate)
  --dry-run        run checks, preview changelog and plan without changing,
                   committing, or pushing anything
  --allow-branch   allow releasing from a branch other than the default branch
  --yes, -y        skip the interactive confirmation prompt
  --watch          after pushing, watch the release workflow with `gh`

Pushing the annotated tag triggers .github/workflows/release.yml, which
verifies, builds the universal macOS bundle, and publishes the GitHub release
directly with the tag's release notes (so installed copies' auto-updaters pick
it up as soon as CI finishes). NO_COLOR=1 disables colors.
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass
import datetime
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from typing import (
    AbstractSet,
    Callable,
    Dict,
    List,
    Mapping,
    Optional,
    Sequence,
    Set,
    TextIO,
    Tuple,
    Union,
)
import urllib.error
import urllib.request

try:
    import readline  # noqa: F401  # enables line editing in input()
except ImportError:
    pass

try:
    import select
    import termios
    import tty
except ImportError:
    select = None  # type: ignore[assignment]
    termios = None  # type: ignore[assignment]
    tty = None  # type: ignore[assignment]


ROOT = Path(__file__).resolve().parent.parent
U64_MAX = (1 << 64) - 1
MANIFEST_SCHEMA = 1
ARCHIVE_CAP = 256 * 1024 * 1024
CHECKSUM_CAP = 1024
GITHUB_API_TIMEOUT = 8.0
MAX_GITHUB_PR_LOOKUPS = 20

CANONICAL_VERSION_RE = re.compile(
    r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$"
)
CONVENTIONAL_RE = re.compile(
    r"^(?P<type>[A-Za-z]+)(?:\((?P<scope>[^)]+)\))?(?P<breaking>!)?:\s*(?P<desc>.+)$"
)
BREAKING_FOOTER_RE = re.compile(r"(?m)^BREAKING[- ]CHANGE:\s*(.+)$")
RELEASE_COMMIT_RE = re.compile(r"^release\s+v", re.IGNORECASE)
GITHUB_USERNAME_RE = re.compile(
    r"^[A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?$"
)
GITHUB_NOREPLY_RE = re.compile(
    r"^(?:[0-9]+\+)?(?P<login>[A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?(?:\[bot\])?)"
    r"@users\.noreply\.github\.com$",
    re.IGNORECASE,
)
CO_AUTHOR_RE = re.compile(
    r"(?im)^Co-authored-by:\s*(?P<name>.+?)\s*<(?P<email>[^>\r\n]+)>\s*$"
)
MERGE_PR_RE = re.compile(
    r"^Merge pull request #(?P<num>[1-9][0-9]*) from (?P<owner>[^/\s]+)/.+$"
)
SUBJECT_PR_RE = re.compile(r"\s+\(#(?P<num>[1-9][0-9]*)\)\s*$")
COPILOT_NOREPLY_RE = re.compile(
    r"^(?:[0-9]+\+)?copilot@users\.noreply\.github\.com$",
    re.IGNORECASE,
)

BOT_EMAILS = frozenset(
    {
        "noreply@github.com",
        "noreply@anthropic.com",
        "noreply@openai.com",
        "noreply@google.com",
    }
)

MAINTENANCE_TYPES = frozenset(
    {"refactor", "docs", "build", "ci", "chore", "test", "style"}
)


class ReleaseError(Exception):
    """Expected release precondition or command failure."""


class Palette:
    """ANSI styles, enabled only when both streams are interactive terminals."""

    def __init__(self, enabled: Optional[bool] = None) -> None:
        if enabled is None:
            enabled = (
                sys.stdout.isatty()
                and sys.stderr.isatty()
                and not os.environ.get("NO_COLOR")
                and os.environ.get("TERM") != "dumb"
            )
        self.enabled = enabled
        self.bold = "\033[1m" if enabled else ""
        self.dim = "\033[2m" if enabled else ""
        self.italic = "\033[3m" if enabled else ""
        self.underline = "\033[4m" if enabled else ""
        self.reverse = "\033[7m" if enabled else ""
        self.strike = "\033[9m" if enabled else ""
        self.no_bold_dim = "\033[22m" if enabled else ""
        self.no_italic = "\033[23m" if enabled else ""
        self.no_underline = "\033[24m" if enabled else ""
        self.no_reverse = "\033[27m" if enabled else ""
        self.no_strike = "\033[29m" if enabled else ""
        self.fg_reset = "\033[39m" if enabled else ""
        self.red = "\033[31m" if enabled else ""
        self.green = "\033[32m" if enabled else ""
        self.yellow = "\033[33m" if enabled else ""
        self.blue = "\033[34m" if enabled else ""
        self.magenta = "\033[35m" if enabled else ""
        self.cyan = "\033[36m" if enabled else ""
        self.step_badge = "\033[1;30;46m" if enabled else ""
        self.dry_badge = "\033[1;30;43m" if enabled else ""
        self.reset = "\033[0m" if enabled else ""


ANSI_ESCAPE_RE = re.compile(r"\033\[[0-9;]*m")
INLINE_MD_RE = re.compile(
    r"`(?P<code>[^`]+)`"
    r"|\[(?P<link_label>[^\]]+)\]\((?P<link_url>https?://[^)\s]+)\)"
    r"|\*\*(?P<bold>[^*]+)\*\*"
    r"|~~(?P<strike>[^~]+)~~"
    r"|(?<!\*)\*(?P<italic>[^*\s][^*]*?)\*(?!\*)"
    r"|(?P<url>https?://[^\s<>)]+)"
    r"|(?<=\s)\((?P<sha>[0-9a-f]{7,12})\)(?=(?:\s|$))"
    r"|(?<=\()(?P<credit_sha>[0-9a-f]{7,12})(?=\s+by\s)"
    r"|(?<![A-Za-z0-9_@.-])@(?P<mention>[A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?)(?!(?:\.[A-Za-z0-9]|[A-Za-z0-9_-]))"
    r"|(?<=[\s(])(?P<pr>#[1-9][0-9]*)(?=$|[\s,.;:!?)\]])"
)
HEADING_RE = re.compile(r"^(#{1,6})\s+(.+?)\s*#*$")
HR_RE = re.compile(r"^(?:[-*_]\s*){3,}$")
ULIST_RE = re.compile(r"^(\s*)[-*+]\s+(.*)$")
OLIST_RE = re.compile(r"^(\s*)(\d+[.)])\s+(.*)$")
SUMMARY_RE = re.compile(
    r"^<summary>(.*?)</summary>$", re.IGNORECASE
)


def terminal_width(
    default: int = 84, minimum: int = 60, maximum: int = 96
) -> int:
    cols = shutil.get_terminal_size((default, 24)).columns
    return max(minimum, min(cols, maximum))


def _visible_len(text: str) -> int:
    return len(ANSI_ESCAPE_RE.sub("", text))


def _truncate_ansi(text: str, max_width: int) -> str:
    """Truncate ANSI-styled text to at most `max_width` visible characters."""
    if max_width <= 0:
        return ""
    if _visible_len(text) <= max_width:
        return text
    limit = max_width - 1 if max_width > 1 else max_width
    out: List[str] = []
    visible = 0
    saw_ansi = False
    pos = 0
    for m in ANSI_ESCAPE_RE.finditer(text):
        chunk = text[pos : m.start()]
        if chunk:
            take = min(len(chunk), limit - visible)
            if take > 0:
                out.append(chunk[:take])
                visible += take
            if visible >= limit:
                break
        out.append(m.group(0))
        saw_ansi = True
        pos = m.end()
    if visible < limit and pos < len(text):
        chunk = text[pos:]
        take = min(len(chunk), limit - visible)
        if take > 0:
            out.append(chunk[:take])
            visible += take
    if max_width > 1:
        out.append("…")
    if saw_ansi:
        out.append("\033[0m")
    return "".join(out)


def _update_sgr_state(active: List[str], esc: str) -> None:
    """Track active SGR attributes so wrapped lines neither bleed nor drop style."""
    codes = esc[2:-1].split(";") if len(esc) > 3 else ["0"]
    for code in codes:
        if code in ("", "0"):
            active.clear()
        elif code == "22":
            active[:] = [s for s in active if s not in ("1", "2")]
        elif code == "23":
            active[:] = [s for s in active if s != "3"]
        elif code == "24":
            active[:] = [s for s in active if s != "4"]
        elif code == "29":
            active[:] = [s for s in active if s != "9"]
        elif code == "39":
            active[:] = [s for s in active if not (s.isdigit() and (30 <= int(s) <= 37 or 90 <= int(s) <= 97))]
        elif code.isdigit():
            n = int(code)
            if 30 <= n <= 37 or 90 <= n <= 97:
                active[:] = [s for s in active if not (s.isdigit() and (30 <= int(s) <= 37 or 90 <= int(s) <= 97))]
            if code not in active:
                active.append(code)


def _wrap_ansi(
    text: str,
    width: int,
    initial_indent: str = "",
    subsequent_indent: str = "",
) -> List[str]:
    """Word-wrap text containing ANSI escapes without splitting URLs or codes."""
    if width <= 10:
        return [f"{initial_indent}{text}"]
    tokens = text.split(" ")
    raw_lines: List[Tuple[str, str]] = []
    prefix = initial_indent
    prefix_w = _visible_len(prefix)
    cur_tokens: List[str] = []
    cur_w = prefix_w

    for tok in tokens:
        tok_w = _visible_len(tok)
        if not cur_tokens:
            cur_tokens.append(tok)
            cur_w = prefix_w + tok_w
            continue
        if cur_w + 1 + tok_w <= width:
            cur_tokens.append(tok)
            cur_w += 1 + tok_w
        else:
            raw_lines.append((prefix, " ".join(cur_tokens)))
            prefix = subsequent_indent
            prefix_w = _visible_len(prefix)
            cur_tokens = [tok]
            cur_w = prefix_w + tok_w

    if cur_tokens:
        raw_lines.append((prefix, " ".join(cur_tokens)))
    if not raw_lines:
        return [initial_indent]

    lines: List[str] = []
    active: List[str] = []
    for idx, (pfx, body) in enumerate(raw_lines):
        reopen = f"\033[{';'.join(active)}m" if active else ""
        for m in ANSI_ESCAPE_RE.finditer(body):
            _update_sgr_state(active, m.group(0))
        close = "\033[0m" if active and idx < len(raw_lines) - 1 else ""
        lines.append(f"{pfx}{reopen}{body}{close}")
    return lines


def _render_inline_markdown(text: str, c: Palette) -> str:
    """Render common inline Markdown spans to ANSI (or clean plain text)."""

    def replace(m: re.Match) -> str:
        code = m.group("code")
        if code is not None:
            if c.enabled:
                return f"{c.cyan}{code}{c.fg_reset}"
            return f"`{code}`"
        link_label = m.group("link_label")
        if link_label is not None:
            url = m.group("link_url")
            if c.enabled:
                return (
                    f"{c.underline}{link_label}{c.no_underline} "
                    f"{c.dim}({url}){c.no_bold_dim}"
                )
            return f"{link_label} ({url})"
        bold = m.group("bold")
        if bold is not None:
            return f"{c.bold}{bold}{c.no_bold_dim}"
        strike = m.group("strike")
        if strike is not None:
            return f"{c.strike}{strike}{c.no_strike}"
        italic = m.group("italic")
        if italic is not None:
            return f"{c.italic}{italic}{c.no_italic}"
        url = m.group("url")
        if url is not None:
            if c.enabled:
                return f"{c.underline}{c.blue}{url}{c.no_underline}{c.fg_reset}"
            return url
        sha = m.group("sha")
        if sha is not None:
            return f"{c.dim}({sha}){c.no_bold_dim}"
        credit_sha = m.group("credit_sha")
        if credit_sha is not None:
            return f"{c.dim}{credit_sha}{c.no_bold_dim}"
        mention = m.group("mention")
        if mention is not None:
            return f"{c.magenta}@{mention}{c.fg_reset}"
        pr = m.group("pr")
        if pr is not None:
            return f"{c.blue}{pr}{c.fg_reset}"
        return m.group(0)

    return INLINE_MD_RE.sub(replace, text)


def render_markdown_ansi(
    markdown: str, palette: Palette, width: int = 72
) -> List[str]:
    """Fast, dependency-free Markdown renderer for terminal release notes."""
    c = palette
    out: List[str] = []
    in_code = False
    in_details = False
    in_breaking = False
    after_heading = False

    def push_blank() -> None:
        if out and out[-1] != "":
            out.append("")

    for raw_line in markdown.rstrip("\n").splitlines():
        stripped = raw_line.strip()

        if stripped.startswith("```"):
            in_code = not in_code
            after_heading = False
            if not in_code:
                push_blank()
            continue

        if in_code:
            indent = "  " * (2 if in_details else 1)
            out.append(f"{indent}{c.cyan}{raw_line}{c.reset}")
            continue

        if not stripped:
            if not after_heading:
                push_blank()
            continue

        low = stripped.lower()
        if low == "<details>":
            in_details = True
            in_breaking = False
            after_heading = False
            push_blank()
            continue
        if low == "</details>":
            in_details = False
            after_heading = False
            push_blank()
            continue

        summary_m = SUMMARY_RE.match(stripped)
        if summary_m:
            title = summary_m.group(1).strip()
            push_blank()
            out.append(
                f"{c.dim}▸ {c.reset}{c.bold}{c.dim}{title}{c.reset} "
                f"{c.dim}(collapsed on GitHub){c.reset}"
            )
            after_heading = True
            continue

        heading_m = HEADING_RE.match(stripped)
        if heading_m:
            level = len(heading_m.group(1))
            title = heading_m.group(2).strip()
            in_breaking = "breaking" in title.lower()
            push_blank()
            rendered_title = _render_inline_markdown(title, c)
            if in_breaking:
                style = f"{c.bold}{c.red}"
            elif level <= 2:
                style = f"{c.bold}{c.cyan}{c.underline}"
            else:
                style = f"{c.bold}{c.cyan}"
            out.append(f"{style}{rendered_title}{c.reset}")
            after_heading = True
            continue

        after_heading = False

        if HR_RE.match(stripped):
            push_blank()
            out.append(f"{c.dim}{'─' * min(width, 40)}{c.reset}")
            continue

        if stripped.startswith(">"):
            quote_text = stripped[1:].lstrip()
            styled = _render_inline_markdown(quote_text, c)
            base = "  " if in_details else ""
            gutter = f"{base}{c.dim}▎{c.reset} "
            out.extend(
                _wrap_ansi(
                    f"{c.italic}{styled}{c.reset}",
                    width,
                    initial_indent=gutter,
                    subsequent_indent=gutter,
                )
            )
            continue

        ulist_m = ULIST_RE.match(raw_line)
        if ulist_m:
            nest = len(ulist_m.group(1))
            item = _render_inline_markdown(ulist_m.group(2).strip(), c)
            base = "  " * (1 if in_details else 0) + " " * nest
            if in_breaking:
                bullet_color = c.red
            elif in_details:
                bullet_color = c.dim
            else:
                bullet_color = c.cyan
            initial = f"{base}{bullet_color}•{c.reset} "
            subsequent = f"{base}  "
            out.extend(
                _wrap_ansi(
                    item,
                    width,
                    initial_indent=initial,
                    subsequent_indent=subsequent,
                )
            )
            continue

        olist_m = OLIST_RE.match(raw_line)
        if olist_m:
            nest = len(olist_m.group(1))
            marker = olist_m.group(2)
            item = _render_inline_markdown(olist_m.group(3).strip(), c)
            base = "  " * (1 if in_details else 0) + " " * nest
            initial = f"{base}{c.cyan}{marker}{c.reset} "
            subsequent = f"{base}{' ' * (len(marker) + 1)}"
            out.extend(
                _wrap_ansi(
                    item,
                    width,
                    initial_indent=initial,
                    subsequent_indent=subsequent,
                )
            )
            continue

        base = "  " if in_details else ""
        styled = _render_inline_markdown(stripped, c)
        out.extend(
            _wrap_ansi(
                styled, width, initial_indent=base, subsequent_indent=base
            )
        )

    while out and out[-1] == "":
        out.pop()
    return out


def render_card(
    title: str,
    body_lines: Sequence[str],
    palette: Palette,
    *,
    width: int = 84,
    indent: str = "  ",
    border_color: Optional[str] = None,
    title_color: Optional[str] = None,
    pad_y: bool = True,
) -> str:
    """Render an open-right framed card so wrapped lines and URLs stay clean."""
    c = palette
    bc = c.cyan if border_color is None else border_color
    tc = f"{c.bold}{c.cyan}" if title_color is None else title_color
    inner_w = max(24, width - len(indent))

    header_prefix = f"╭─ {title} "
    dash_count = max(3, inner_w - _visible_len(header_prefix))
    top = (
        f"{indent}{bc}╭─{c.reset} {tc}{title}{c.reset} "
        f"{bc}{'─' * dash_count}{c.reset}"
    )
    bottom = f"{indent}{bc}╰{'─' * (inner_w - 1)}{c.reset}"
    gutter = f"{indent}{bc}│{c.reset}"

    lines = [top]
    if pad_y:
        lines.append(gutter)
    for line in body_lines:
        lines.append(f"{gutter}  {line}" if line else gutter)
    if pad_y:
        lines.append(gutter)
    lines.append(bottom)
    return "\n".join(lines)


class Reporter:
    """Structured terminal reporter with clear step banners and framed cards."""

    def __init__(self, total_steps: int, dry_run: bool = False) -> None:
        self.c = Palette()
        self.step_num = 0
        self.total_steps = total_steps
        self.dry_run = dry_run
        self.width = terminal_width()

    def _indent(self) -> str:
        return "  " if self.step_num else ""

    def banner(self, current: str, branch: str, remote: str) -> None:
        c = self.c
        meta = (
            f"{c.dim}current{c.reset} {c.bold}v{current}{c.reset}"
            f"  {c.dim}·{c.reset}  "
            f"{c.bold}{branch}{c.reset} {c.dim}->{c.reset} {c.bold}{remote}{c.reset}"
        )
        if self.dry_run:
            badge = (
                f"{c.dry_badge} DRY RUN {c.reset}"
                if c.enabled
                else "[DRY RUN]"
            )
            meta = f"{meta}   {badge}"
        print(
            render_card(
                "Cometty Release",
                [meta],
                c,
                width=self.width,
                indent="",
                border_color=c.yellow if self.dry_run else c.blue,
                title_color=f"{c.bold}{c.yellow if self.dry_run else c.blue}",
                pad_y=False,
            ),
            flush=True,
        )

    def step(self, title: str) -> None:
        self.step_num += 1
        c = self.c
        if c.enabled:
            badge_plain = f" STEP {self.step_num}/{self.total_steps} "
            badge = f"{c.step_badge}{badge_plain}{c.reset}"
        else:
            badge_plain = f"[STEP {self.step_num}/{self.total_steps}]"
            badge = badge_plain
        used = len(badge_plain) + 1 + len(title) + 1
        rule_len = max(3, self.width - used)
        rule = f"{c.dim}{'─' * rule_len}{c.reset}"
        print(f"\n{badge} {c.bold}{title}{c.reset} {rule}", flush=True)

    def markdown_card(self, title: str, markdown: str) -> None:
        content_width = max(36, self.width - 6)
        rendered = render_markdown_ansi(markdown, self.c, width=content_width)
        print(
            "\n"
            + render_card(
                title,
                rendered,
                self.c,
                width=self.width,
                indent="  ",
                border_color=self.c.cyan,
                title_color=f"{self.c.bold}{self.c.cyan}",
            ),
            flush=True,
        )

    def success_card(
        self, tag: str, repo_url: Optional[str]
    ) -> None:
        c = self.c
        lines = [
            "The release workflow will verify, build the macOS bundle, "
            f"and publish {c.bold}{tag}{c.reset} directly."
        ]
        if repo_url:
            actions_url = f"{repo_url}/actions/workflows/release.yml"
            release_url = f"{repo_url}/releases/tag/{tag}"
            url_style = f"{c.underline}{c.blue}" if c.enabled else ""
            url_end = f"{c.no_underline}{c.fg_reset}" if c.enabled else ""
            lines.append("")
            lines.append(
                f"{c.dim}Actions:{c.reset} {url_style}{actions_url}{url_end}"
            )
            lines.append(
                f"{c.dim}Release:{c.reset} {url_style}{release_url}{url_end}"
            )
        print(
            "\n"
            + render_card(
                f"✓ Released {tag}",
                lines,
                c,
                width=self.width,
                indent="",
                border_color=c.green,
                title_color=f"{c.bold}{c.green}",
            ),
            flush=True,
        )

    def ok(self, message: str) -> None:
        c = self.c
        print(
            f"{self._indent()}{c.green}{c.bold}✓{c.reset} {message}",
            flush=True,
        )

    def info(self, message: str) -> None:
        print(f"{self._indent()}{message}", flush=True)

    def warn(self, message: str) -> None:
        c = self.c
        print(
            f"{self._indent()}{c.yellow}{c.bold}warning:{c.reset} {message}",
            file=sys.stderr,
            flush=True,
        )

    def error(self, message: str) -> None:
        c = self.c
        print(
            f"{self._indent()}{c.red}{c.bold}error:{c.reset} {message}",
            file=sys.stderr,
            flush=True,
        )

    def refuse(self, message: str) -> None:
        """Stop a real release; in dry-run mode warn and continue."""
        if self.dry_run:
            self.warn(f"a real release would stop here: {message}")
        else:
            raise ReleaseError(message)


# ---------------------------------------------------------------------------
# Pure helpers: versions, Cargo files, git URLs, Conventional Commits
# ---------------------------------------------------------------------------


def parse_version(raw: str) -> Optional[Tuple[int, int, int]]:
    """Parse a canonical X.Y.Z version matching src/update/version.rs."""
    m = CANONICAL_VERSION_RE.match(raw)
    if not m:
        return None
    parts = (int(m.group(1)), int(m.group(2)), int(m.group(3)))
    if any(p > U64_MAX for p in parts):
        return None
    return parts


def parse_tag(tag: str) -> Optional[Tuple[int, int, int]]:
    """Parse a canonical vX.Y.Z tag."""
    if not tag.startswith("v"):
        return None
    return parse_version(tag[1:])


def format_version(version: Tuple[int, int, int]) -> str:
    return f"{version[0]}.{version[1]}.{version[2]}"


def bump_version(
    current: Tuple[int, int, int], bump: str
) -> Tuple[int, int, int]:
    major, minor, patch = current
    if bump == "patch":
        return (major, minor, patch + 1)
    if bump == "minor":
        return (major, minor + 1, 0)
    if bump == "major":
        return (major + 1, 0, 0)
    raise ValueError(f"unknown bump: {bump}")


def normalize_repo_url(remote_url: str) -> Optional[str]:
    """Turn a GitHub HTTPS or SSH remote URL into https://host/owner/repo."""
    url = remote_url.strip()
    if not url:
        return None
    ssh_scp = re.match(r"^[^@]+@([^:]+):(.+)$", url)
    if ssh_scp:
        host, path = ssh_scp.group(1), ssh_scp.group(2)
        url = f"https://{host}/{path}"
    elif url.startswith("ssh://"):
        m = re.match(r"^ssh://(?:[^@]+@)?([^/]+)/(.+)$", url)
        if not m:
            return None
        url = f"https://{m.group(1)}/{m.group(2)}"
    elif not re.match(r"^https?://", url):
        return None

    url = url.rstrip("/")
    if url.endswith(".git"):
        url = url[:-4]
    return url


def read_cargo_version(text: str) -> Optional[str]:
    """Read version = "..." strictly from the [package] section of Cargo.toml."""
    in_package = False
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith("[") and not stripped.startswith("[["):
            in_package = stripped == "[package]"
            continue
        if in_package:
            m = re.match(r'^version\s*=\s*"([^"]*)"', stripped)
            if m:
                return m.group(1)
    return None


def replace_cargo_version(text: str, new_version: str) -> str:
    """Replace only [package].version in Cargo.toml, preserving everything else."""
    lines = text.splitlines(keepends=True)
    in_package = False
    replaced = False
    out: List[str] = []
    for line in lines:
        stripped = line.strip()
        if stripped.startswith("[") and not stripped.startswith("[["):
            in_package = stripped == "[package]"
        elif in_package and not replaced:
            m = re.match(r'^(\s*version\s*=\s*")[^"]*(".*)$', line, re.DOTALL)
            if m:
                line = f"{m.group(1)}{new_version}{m.group(2)}"
                replaced = True
        out.append(line)
    if not replaced:
        raise ValueError("could not locate [package] version in Cargo.toml")
    return "".join(out)


def read_lock_version(text: str, package: str = "cometty") -> Optional[str]:
    """Read the version for `package` from Cargo.lock."""
    blocks = re.split(r"(?m)^\[\[package\]\]\s*$", text)
    for block in blocks[1:]:
        name_m = re.search(r'(?m)^name\s*=\s*"([^"]*)"', block)
        if name_m and name_m.group(1) == package:
            ver_m = re.search(r'(?m)^version\s*=\s*"([^"]*)"', block)
            if ver_m:
                return ver_m.group(1)
    return None


def is_valid_github_username(login: Optional[str]) -> bool:
    """Return True if `login` is a valid GitHub user handle."""
    if not login or "--" in login:
        return False
    return bool(GITHUB_USERNAME_RE.match(login))


def parse_github_repo(repo_url: Optional[str]) -> Optional[Tuple[str, str]]:
    """Extract (owner, repo) from a github.com URL, or None for other hosts."""
    if not repo_url:
        return None
    m = re.match(
        r"^https?://github\.com/([^/\s]+)/([^/\s]+)/?$",
        repo_url.strip(),
        re.IGNORECASE,
    )
    if not m:
        return None
    owner, repo = m.group(1), m.group(2)
    if repo.endswith(".git"):
        repo = repo[:-4]
    if not owner or not repo:
        return None
    return (owner, repo)


def parse_github_noreply_login(email: str) -> Optional[str]:
    """Extract the GitHub login from a users.noreply.github.com email."""
    m = GITHUB_NOREPLY_RE.match(email.strip())
    return m.group("login") if m else None


def is_bot_identity(
    name: str,
    email: str,
    login: Optional[str] = None,
    author_type: Optional[str] = None,
) -> bool:
    """Return True for automated bots and AI co-author system identities."""
    if author_type and author_type.strip().lower() == "bot":
        return True
    if login and login.strip().lower().endswith("[bot]"):
        return True
    if name and name.strip().lower().endswith("[bot]"):
        return True
    em = email.strip().lower()
    if not em:
        return False
    if em in BOT_EMAILS:
        return True
    if em.endswith("[bot]@users.noreply.github.com"):
        return True
    if COPILOT_NOREPLY_RE.match(em):
        return True
    return False


def parse_co_authors(body: str) -> Tuple[Tuple[str, str], ...]:
    """Extract (name, email) pairs from Co-authored-by trailers in a commit body."""
    if not body:
        return ()
    out: List[Tuple[str, str]] = []
    for m in CO_AUTHOR_RE.finditer(body):
        name = m.group("name").strip()
        email = m.group("email").strip()
        if name or email:
            out.append((name, email))
    return tuple(out)


@dataclass(frozen=True)
class MergePrInfo:
    pr_number: int
    fork_owner: Optional[str] = None


def parse_merge_commit_subject(subject: str) -> Optional[MergePrInfo]:
    """Parse a GitHub PR merge commit subject into (pr_number, fork_owner)."""
    m = MERGE_PR_RE.match(subject.strip())
    if not m:
        return None
    owner = m.group("owner").strip()
    return MergePrInfo(
        pr_number=int(m.group("num")),
        fork_owner=owner if is_valid_github_username(owner) else None,
    )


def extract_subject_pr_number(text: str) -> Optional[int]:
    """Extract a trailing squash-merge PR reference like `(#12)` from text."""
    m = SUBJECT_PR_RE.search(text.strip())
    return int(m.group("num")) if m else None


def strip_trailing_pr_number(text: str, pr_number: int) -> str:
    """Strip a matching trailing `(#N)` suffix so PR attribution is not duplicated."""
    cleaned = re.sub(rf"\s+\(#{pr_number}\)\s*$", "", text).strip()
    return cleaned if cleaned else text


def parse_maintainer_specs(
    specs: Sequence[str],
) -> Tuple[Set[str], Set[str]]:
    """Parse comma-separated maintainer logins/emails into lowercased sets."""
    logins: Set[str] = set()
    emails: Set[str] = set()
    for raw in specs:
        for item in raw.split(","):
            token = item.strip()
            if not token:
                continue
            if "@" in token and not token.startswith("@"):
                emails.add(token.lower())
            else:
                login = token.lstrip("@").strip().lower()
                if login:
                    logins.add(login)
    return logins, emails


@dataclass(frozen=True)
class Commit:
    sha: str
    short_sha: str
    subject: str
    body: str
    kind: Optional[str]
    scope: Optional[str]
    description: str
    breaking: bool
    breaking_note: Optional[str]
    is_release_commit: bool
    author_name: str = ""
    author_email: str = ""
    co_authors: Tuple[Tuple[str, str], ...] = ()
    subject_pr_number: Optional[int] = None


@dataclass(frozen=True)
class GitHubCommitMeta:
    login: Optional[str] = None
    is_bot: bool = False
    author_email: str = ""
    pr_number: Optional[int] = None


@dataclass(frozen=True)
class CommitCredit:
    contributors: Tuple[str, ...]
    pr_number: Optional[int] = None


def parse_commit(
    sha: str,
    short_sha: str,
    subject: str,
    body: str,
    author_name: str = "",
    author_email: str = "",
) -> Commit:
    subject = subject.strip()
    body = body.strip()
    m = CONVENTIONAL_RE.match(subject)
    footer_m = BREAKING_FOOTER_RE.search(body) if body else None
    breaking_note = footer_m.group(1).strip() if footer_m else None

    if m:
        kind = m.group("type").lower()
        scope = m.group("scope").strip() if m.group("scope") else None
        description = m.group("desc").strip()
        breaking = bool(m.group("breaking")) or breaking_note is not None
        is_release = kind == "chore" and (
            scope == "release" or bool(RELEASE_COMMIT_RE.match(description))
        )
    else:
        kind = None
        scope = None
        description = subject
        breaking = breaking_note is not None
        is_release = False

    return Commit(
        sha=sha,
        short_sha=short_sha,
        subject=subject,
        body=body,
        kind=kind,
        scope=scope,
        description=description,
        breaking=breaking,
        breaking_note=breaking_note,
        is_release_commit=is_release,
        author_name=author_name.strip(),
        author_email=author_email.strip(),
        co_authors=parse_co_authors(body),
        subject_pr_number=extract_subject_pr_number(subject),
    )


def parse_git_log(raw: str) -> List[Commit]:
    """Parse git log output formatted with %H%x1f%h%x1f%an%x1f%ae%x1f%s%x1f%b%x1e."""
    commits: List[Commit] = []
    for record in raw.split("\x1e"):
        record = record.strip("\r\n")
        if not record:
            continue
        fields = record.split("\x1f", 5)
        if len(fields) < 5:
            continue
        sha = fields[0].strip()
        short_sha = fields[1].strip()
        author_name = fields[2].strip()
        author_email = fields[3].strip()
        subject = fields[4].strip()
        body = fields[5] if len(fields) > 5 else ""
        if not sha or not subject:
            continue
        commits.append(
            parse_commit(
                sha,
                short_sha,
                subject,
                body,
                author_name=author_name,
                author_email=author_email,
            )
        )
    return commits


def select_previous_tag(
    tags: Sequence[str],
    exclude_tag: Optional[str] = None,
    max_version: Optional[Tuple[int, int, int]] = None,
) -> Optional[str]:
    """Pick the highest canonical vX.Y.Z tag from `tags`."""
    candidates: List[Tuple[Tuple[int, int, int], str]] = []
    for tag in tags:
        tag = tag.strip()
        if not tag or tag == exclude_tag:
            continue
        ver = parse_tag(tag)
        if ver is None:
            continue
        if max_version is not None and ver >= max_version:
            continue
        candidates.append((ver, tag))
    if not candidates:
        return None
    candidates.sort(key=lambda item: item[0], reverse=True)
    return candidates[0][1]


def suggest_bump(
    current: Tuple[int, int, int], commits: Sequence[Commit]
) -> Tuple[str, str]:
    """Suggest patch/minor/major from Conventional Commits and summarize counts."""
    meaningful = [c for c in commits if not c.is_release_commit]
    counts: Dict[str, int] = {
        "breaking": 0,
        "feat": 0,
        "fix": 0,
        "perf": 0,
        "mem": 0,
        "maint": 0,
        "other": 0,
    }
    for c in meaningful:
        if c.breaking:
            counts["breaking"] += 1
        if c.kind == "feat":
            counts["feat"] += 1
        elif c.kind in ("fix", "revert"):
            counts["fix"] += 1
        elif c.kind == "perf":
            counts["perf"] += 1
        elif c.kind == "mem":
            counts["mem"] += 1
        elif c.kind in MAINTENANCE_TYPES:
            counts["maint"] += 1
        else:
            counts["other"] += 1

    parts = [
        f"{counts[key]} {label}"
        for key, label in (
            ("breaking", "breaking"),
            ("feat", "feat"),
            ("fix", "fix"),
            ("perf", "perf"),
            ("mem", "mem"),
            ("other", "other"),
            ("maint", "maintenance"),
        )
        if counts[key]
    ]
    summary = ", ".join(parts) if parts else "no changes"

    if counts["breaking"]:
        if current[0] == 0:
            return "minor", f"{summary} (0.x breaking -> minor)"
        return "major", summary
    if counts["feat"]:
        return "minor", summary
    return "patch", summary


def resolve_commit_credits(
    commits: Sequence[Commit],
    *,
    maintainer_logins: AbstractSet[str] = frozenset(),
    maintainer_emails: AbstractSet[str] = frozenset(),
    merge_prs: Optional[Mapping[str, MergePrInfo]] = None,
    github_commits: Optional[Mapping[str, GitHubCommitMeta]] = None,
) -> Dict[str, CommitCredit]:
    """Resolve inline external contributor credits for non-release commits."""
    merge_prs_map: Mapping[str, MergePrInfo] = merge_prs or {}
    github_commits_map: Mapping[str, GitHubCommitMeta] = github_commits or {}
    maint_logins = {login.strip().lower() for login in maintainer_logins if login.strip()}
    maint_emails = {email.strip().lower() for email in maintainer_emails if email.strip()}
    email_to_login: Dict[str, str] = {}
    email_is_bot: Set[str] = set()

    for meta in github_commits_map.values():
        em = meta.author_email.strip().lower()
        if not em:
            continue
        if meta.is_bot:
            email_is_bot.add(em)
        elif meta.login:
            email_to_login[em] = meta.login
            if meta.login.lower() in maint_logins:
                maint_emails.add(em)

    def resolve_primary(c: Commit) -> Tuple[Optional[str], bool, bool]:
        gh = github_commits_map.get(c.sha)
        em = c.author_email.strip().lower()
        if gh is not None and (gh.login or gh.is_bot):
            login = gh.login
            is_bot = gh.is_bot or is_bot_identity(
                c.author_name, c.author_email, login, None
            )
            is_maint = bool(login and login.lower() in maint_logins)
            return login, is_maint, is_bot
        noreply = parse_github_noreply_login(c.author_email)
        login = noreply or (email_to_login.get(em) if em else None)
        if login is None:
            mp = merge_prs_map.get(c.sha)
            if (
                mp is not None
                and mp.fork_owner is not None
                and c.author_name.strip().lower() == mp.fork_owner.lower()
            ):
                login = mp.fork_owner
        is_bot = (em in email_is_bot) or is_bot_identity(
            c.author_name, c.author_email, login, None
        )
        is_maint = bool(login and login.lower() in maint_logins) or (
            bool(em) and em in maint_emails
        )
        return login, is_maint, is_bot

    # Track distinct external primary authors per fork PR for safe offline fallback.
    pr_external_authors: Dict[int, Set[str]] = {}
    primary_state: Dict[str, Tuple[Optional[str], bool, bool]] = {}
    for c in commits:
        if c.is_release_commit:
            continue
        state = resolve_primary(c)
        primary_state[c.sha] = state
        _, is_maint, is_bot = state
        if is_maint or is_bot:
            continue
        mp = merge_prs_map.get(c.sha)
        if mp and mp.fork_owner and mp.fork_owner.lower() not in maint_logins:
            author_key = (
                c.author_email.strip().lower()
                or c.author_name.strip().lower()
                or c.sha
            )
            pr_external_authors.setdefault(mp.pr_number, set()).add(author_key)

    credits: Dict[str, CommitCredit] = {}
    for c in commits:
        if c.is_release_commit:
            continue
        login, is_maint, is_bot = primary_state[c.sha]
        mp = merge_prs_map.get(c.sha)
        gh = github_commits_map.get(c.sha)

        labels: List[str] = []
        seen_labels: Set[str] = set()
        seen_emails: Set[str] = set()

        def add_contributor(
            resolved_login: Optional[str], name: str, email: str
        ) -> None:
            em = email.strip().lower()
            if em and em in seen_emails:
                return
            if is_valid_github_username(resolved_login):
                label = f"@{resolved_login}"
            else:
                label = name.strip()
            if not label:
                return
            key = label.lower()
            if key in seen_labels:
                if em:
                    seen_emails.add(em)
                return
            seen_labels.add(key)
            if em:
                seen_emails.add(em)
            labels.append(label)

        if not is_maint and not is_bot and (login or c.author_name or c.author_email):
            resolved_login = login
            if (
                resolved_login is None
                and mp is not None
                and mp.fork_owner is not None
                and mp.fork_owner.lower() not in maint_logins
            ):
                ext_authors = pr_external_authors.get(mp.pr_number, set())
                if (
                    c.author_name.strip().lower() == mp.fork_owner.lower()
                    or len(ext_authors) == 1
                ):
                    resolved_login = mp.fork_owner
            add_contributor(resolved_login, c.author_name, c.author_email)

        for co_name, co_email in c.co_authors:
            co_em = co_email.strip().lower()
            co_noreply = parse_github_noreply_login(co_email)
            co_login = co_noreply or (email_to_login.get(co_em) if co_em else None)
            co_bot = (co_em in email_is_bot) or is_bot_identity(
                co_name, co_email, co_login, None
            )
            co_maint = bool(co_login and co_login.lower() in maint_logins) or (
                bool(co_em) and co_em in maint_emails
            )
            if not co_maint and not co_bot:
                add_contributor(co_login, co_name, co_email)

        if not labels:
            continue

        pr_number: Optional[int] = None
        if mp is not None:
            pr_number = mp.pr_number
        elif c.subject_pr_number is not None:
            pr_number = c.subject_pr_number
        elif gh is not None and gh.pr_number is not None:
            pr_number = gh.pr_number

        credits[c.sha] = CommitCredit(
            contributors=tuple(labels),
            pr_number=pr_number,
        )

    return credits


def _format_bullet(
    description: str,
    short_sha: str,
    scope: Optional[str] = None,
    prefix: Optional[str] = None,
    credit: Optional[CommitCredit] = None,
) -> str:
    label = ""
    if prefix and scope:
        label = f"**{prefix}({scope}):** "
    elif prefix:
        label = f"**{prefix}:** "
    elif scope:
        label = f"**{scope}:** "
    text = description
    if credit and credit.contributors:
        who = ", ".join(credit.contributors)
        if credit.pr_number is not None:
            text = strip_trailing_pr_number(text, credit.pr_number)
            ref = f"PR #{credit.pr_number} by {who}"
        else:
            ref = f"{short_sha} by {who}"
    else:
        ref = short_sha
    return f"- {label}{text} ({ref})"


def render_changelog(
    commits: Sequence[Commit],
    prev_tag: Optional[str],
    target_ref: Optional[str],
    repo_url: Optional[str],
    credits: Optional[Mapping[str, CommitCredit]] = None,
) -> str:
    """Render grouped GitHub-flavored Markdown release notes."""
    breaking_lines: List[str] = []
    feat_lines: List[str] = []
    fix_lines: List[str] = []
    perf_lines: List[str] = []
    other_lines: List[str] = []
    maint_lines: List[str] = []

    for c in commits:
        if c.is_release_commit:
            continue

        credit = credits.get(c.sha) if credits else None

        if c.breaking:
            note = c.breaking_note or c.description
            breaking_lines.append(
                _format_bullet(note, c.short_sha, scope=c.scope, credit=credit)
            )
            # If `!` had no separate footer, avoid duplicating the exact line.
            if c.breaking_note is None:
                continue

        if c.kind == "feat":
            feat_lines.append(
                _format_bullet(
                    c.description, c.short_sha, scope=c.scope, credit=credit
                )
            )
        elif c.kind == "fix":
            fix_lines.append(
                _format_bullet(
                    c.description, c.short_sha, scope=c.scope, credit=credit
                )
            )
        elif c.kind == "revert":
            fix_lines.append(
                _format_bullet(
                    f"Revert: {c.description}",
                    c.short_sha,
                    scope=c.scope,
                    credit=credit,
                )
            )
        elif c.kind in ("perf", "mem"):
            perf_lines.append(
                _format_bullet(
                    c.description, c.short_sha, scope=c.scope, credit=credit
                )
            )
        elif c.kind in MAINTENANCE_TYPES:
            maint_lines.append(
                _format_bullet(
                    c.description,
                    c.short_sha,
                    scope=c.scope,
                    prefix=c.kind,
                    credit=credit,
                )
            )
        else:
            other_lines.append(
                _format_bullet(
                    c.description, c.short_sha, scope=c.scope, credit=credit
                )
            )

    sections: List[str] = []
    for heading, lines in (
        ("Breaking Changes", breaking_lines),
        ("Features", feat_lines),
        ("Bug Fixes", fix_lines),
        ("Performance & Memory", perf_lines),
        ("Other Changes", other_lines),
    ):
        if lines:
            sections.append(f"### {heading}\n\n" + "\n".join(lines))

    if maint_lines:
        sections.append(
            "<details>\n"
            "<summary>Maintenance</summary>\n\n"
            + "\n".join(maint_lines)
            + "\n\n</details>"
        )

    if not sections:
        sections.append("No notable changes.")

    if prev_tag and target_ref and repo_url:
        sections.append(
            f"**Full Changelog**: {repo_url}/compare/{prev_tag}...{target_ref}"
        )

    return "\n\n".join(sections) + "\n"


def format_tag_message(tag: str, notes: str) -> str:
    body = notes.strip()
    if not body:
        return f"cometty {tag}\n"
    return f"cometty {tag}\n\n{body}\n"


CHANGELOG_FILE = "CHANGELOG.md"
CHANGELOG_HEADER = (
    "# Changelog\n\n"
    "Release notes for every Cometty version, newest first. "
    "`scripts/release.py` adds each entry in the release commit, and the app "
    "embeds this file to show what changed after an upgrade "
    "(`docs/guide/sessions-and-updates.md#whats-new`).\n"
)
CHANGELOG_ENTRY_RE = re.compile(
    r"^## (0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*) - (\d{4}-\d{2}-\d{2})[ \t]*$",
    re.MULTILINE,
)


def format_changelog_entry(version: str, date: str, notes: str) -> str:
    """One `## X.Y.Z - YYYY-MM-DD` section; the notes' own `###` headings nest under it."""
    if parse_version(version) is None:
        raise ReleaseError(f"version must be canonical X.Y.Z: {version}")
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", date):
        raise ReleaseError(f"date must be YYYY-MM-DD: {date!r}")
    return f"## {version} - {date}\n\n{notes.strip()}\n"


def changelog_versions(text: str) -> List[str]:
    """The versions that have an entry, in file order."""
    return [
        f"{m.group(1)}.{m.group(2)}.{m.group(3)}"
        for m in CHANGELOG_ENTRY_RE.finditer(text)
    ]


def prepend_changelog(
    existing: Optional[str], version: str, date: str, notes: str
) -> str:
    """Add `version`'s entry above every other one, keeping the header.

    Refuses a version that already has an entry, so a retried release cannot
    duplicate it.
    """
    entry = format_changelog_entry(version, date, notes)
    if existing is None or not existing.strip():
        return f"{CHANGELOG_HEADER}\n{entry}"
    if version in changelog_versions(existing):
        raise ReleaseError(f"{CHANGELOG_FILE} already has an entry for {version}")
    first = CHANGELOG_ENTRY_RE.search(existing)
    if first is None:
        return f"{existing.rstrip()}\n\n{entry}"
    head = existing[: first.start()].rstrip() + "\n\n"
    return f"{head}{entry}\n{existing[first.start():]}"


def restore_changelog(path: Path, before: Optional[str]) -> None:
    """Put the changelog back as it was: rewrite it, or remove a new one."""
    if before is None:
        path.unlink(missing_ok=True)
    else:
        path.write_text(before, encoding="utf-8")


def render_full_changelog(entries: Sequence[Tuple[str, str, str]]) -> str:
    """Build the whole file from `(version, date, notes)`, newest first."""
    ordered = sorted(
        entries, key=lambda e: parse_version(e[0]) or (0, 0, 0), reverse=True
    )
    text: Optional[str] = None
    # Prepending oldest first leaves the newest on top.
    for version, date, notes in reversed(ordered):
        text = prepend_changelog(text, version, date, notes)
    return text if text is not None else f"{CHANGELOG_HEADER}"


def extract_tag_notes(object_type: str, body: str) -> Optional[str]:
    """Return release notes from an annotated tag body, or None to regenerate."""
    if object_type.strip() != "tag":
        return None
    cleaned = body.strip()
    if not cleaned:
        return None
    return cleaned + "\n"


# ---------------------------------------------------------------------------
# Git & command helpers
# ---------------------------------------------------------------------------


def run_cmd(
    cmd: Sequence[str],
    *,
    capture: bool = True,
    check: bool = True,
    cwd: Optional[Path] = None,
) -> subprocess.CompletedProcess:
    return subprocess.run(
        list(cmd),
        cwd=str(ROOT if cwd is None else cwd),
        text=True,
        stdout=subprocess.PIPE if capture else None,
        stderr=subprocess.PIPE if capture else None,
        check=check,
    )


def run_git(
    *args: str, capture: bool = True, check: bool = True
) -> subprocess.CompletedProcess:
    return run_cmd(["git", *args], capture=capture, check=check)


def default_branch_for_remote(remote: str) -> str:
    res = run_git(
        "symbolic-ref",
        "--quiet",
        "--short",
        f"refs/remotes/{remote}/HEAD",
        check=False,
    )
    if res.returncode == 0:
        ref = res.stdout.strip()
        prefix = f"{remote}/"
        if ref.startswith(prefix) and len(ref) > len(prefix):
            return ref[len(prefix) :]
    return "main"


def resolve_repo_url(
    remote: str = "origin", explicit: Optional[str] = None
) -> Optional[str]:
    if explicit:
        return normalize_repo_url(explicit)
    res = run_git("remote", "get-url", remote, check=False)
    if res.returncode == 0:
        normalized = normalize_repo_url(res.stdout.strip())
        if normalized:
            return normalized
    server = os.environ.get("GITHUB_SERVER_URL", "").rstrip("/")
    repo = os.environ.get("GITHUB_REPOSITORY", "").strip("/")
    if server and repo:
        return f"{server}/{repo}"
    return None


def find_previous_tag(
    to_ref: str,
    exclude_tag: Optional[str] = None,
    max_version: Optional[Tuple[int, int, int]] = None,
) -> Optional[str]:
    res = run_git("tag", "--merged", to_ref, "--list", "v*", check=False)
    if res.returncode != 0:
        return None
    return select_previous_tag(
        res.stdout.splitlines(),
        exclude_tag=exclude_tag,
        max_version=max_version,
    )


def collect_commits(prev_tag: Optional[str], to_ref: str) -> List[Commit]:
    rev_range = f"{prev_tag}..{to_ref}" if prev_tag else to_ref
    res = run_git(
        "log",
        "--no-merges",
        "--format=%H%x1f%h%x1f%an%x1f%ae%x1f%s%x1f%b%x1e",
        rev_range,
        check=False,
    )
    if res.returncode != 0:
        detail = res.stderr.strip() or f"git log failed for {rev_range}"
        raise ReleaseError(detail)
    return parse_git_log(res.stdout)


def collect_merge_pr_info(
    prev_tag: Optional[str], to_ref: str
) -> Dict[str, MergePrInfo]:
    """Map commit SHAs in prev_tag..to_ref to PR info from GitHub merge commits."""
    rev_range = f"{prev_tag}..{to_ref}" if prev_tag else to_ref
    res = run_git(
        "log",
        "--merges",
        "--first-parent",
        "--format=%H%x1f%P%x1f%s%x1e",
        rev_range,
        check=False,
    )
    if res.returncode != 0:
        return {}
    mapping: Dict[str, MergePrInfo] = {}
    for record in res.stdout.split("\x1e"):
        record = record.strip("\r\n")
        if not record:
            continue
        parts = record.split("\x1f", 2)
        if len(parts) < 3:
            continue
        parents = parts[1].strip().split()
        subject = parts[2].strip()
        if len(parents) < 2:
            continue
        pr_info = parse_merge_commit_subject(subject)
        if pr_info is None:
            continue
        rev_res = run_git("rev-list", f"{parents[0]}..{parents[1]}", check=False)
        if rev_res.returncode != 0:
            continue
        for sha in rev_res.stdout.splitlines():
            sha = sha.strip()
            if sha and sha not in mapping:
                mapping[sha] = pr_info
    return mapping


def collect_maintainer_emails(to_ref: str = "HEAD") -> Set[str]:
    """Infer maintainer emails from canonical release tags/commits (or root)."""
    emails: Set[str] = set()

    tag_res = run_git(
        "for-each-ref",
        "--format=%(refname:short)%x1f%(objecttype)%x1f%(taggeremail)",
        "refs/tags/v*",
        check=False,
    )
    if tag_res.returncode == 0:
        for line in tag_res.stdout.splitlines():
            parts = line.split("\x1f")
            if len(parts) < 3:
                continue
            tag_name, obj_type, raw_email = parts[0], parts[1], parts[2]
            if obj_type.strip() != "tag" or parse_tag(tag_name.strip()) is None:
                continue
            em = raw_email.strip().strip("<>").strip().lower()
            if em:
                emails.add(em)

    rel_res = run_git(
        "log",
        "--no-merges",
        "--regexp-ignore-case",
        "--fixed-strings",
        "--grep=chore",
        "--format=%ae%x1f%s",
        to_ref,
        check=False,
    )
    if rel_res.returncode == 0:
        for line in rel_res.stdout.splitlines():
            parts = line.split("\x1f", 1)
            if len(parts) < 2:
                continue
            em, subj = parts[0].strip().lower(), parts[1].strip()
            if em and parse_commit("", "", subj, "").is_release_commit:
                emails.add(em)

    if not emails:
        root_res = run_git(
            "log",
            "--max-parents=0",
            "--format=%ae",
            to_ref,
            check=False,
        )
        if root_res.returncode == 0:
            for line in root_res.stdout.splitlines():
                em = line.strip().lower()
                if em:
                    emails.add(em)

    return emails


def _resolve_commit_sha(ref: str) -> Optional[str]:
    res = run_git(
        "rev-parse", "--verify", "--quiet", f"{ref}^{{commit}}", check=False
    )
    if res.returncode != 0:
        return None
    sha = res.stdout.strip()
    return sha or None


def resolve_remote_head_sha(
    to_sha: str,
    base_sha: Optional[str],
    remote: str,
    remote_head_hint: Optional[str] = None,
) -> Optional[str]:
    """Find the highest commit at or below `to_sha` expected to exist on `remote`."""
    candidate: Optional[str] = None
    if remote_head_hint:
        mb = run_git("merge-base", to_sha, remote_head_hint, check=False)
        if mb.returncode == 0 and mb.stdout.strip():
            candidate = mb.stdout.strip()
    elif os.environ.get("GITHUB_ACTIONS") == "true":
        candidate = to_sha
    else:
        contains = run_git("branch", "-r", "--contains", to_sha, check=False)
        prefix = f"{remote}/"
        if contains.returncode == 0 and any(
            line.strip().startswith(prefix)
            for line in contains.stdout.splitlines()
        ):
            candidate = to_sha
        else:
            default_branch = default_branch_for_remote(remote)
            for remote_ref in (
                f"refs/remotes/{remote}/{default_branch}",
                f"refs/remotes/{remote}/HEAD",
            ):
                mb = run_git("merge-base", to_sha, remote_ref, check=False)
                if mb.returncode == 0 and mb.stdout.strip():
                    candidate = mb.stdout.strip()
                    break

    if not candidate:
        return None
    if base_sha:
        if candidate == base_sha:
            return None
        anc = run_git(
            "merge-base", "--is-ancestor", candidate, base_sha, check=False
        )
        if anc.returncode == 0:
            return None
    return candidate


class GitHubClient:
    """Minimal stdlib-only GitHub REST client with optional `gh` CLI auth."""

    def __init__(
        self,
        *,
        token: Optional[str] = None,
        use_gh: Optional[bool] = None,
        timeout: float = GITHUB_API_TIMEOUT,
    ) -> None:
        self._token = (
            token
            if token is not None
            else (
                os.environ.get("GH_TOKEN")
                or os.environ.get("GITHUB_TOKEN")
                or None
            )
        )
        self._use_gh = (
            (self._token is None and shutil.which("gh") is not None)
            if use_gh is None
            else use_gh
        )
        self._timeout = timeout
        self.disabled = False
        self.last_error: Optional[str] = None

    def get_json(self, endpoint: str) -> Optional[object]:
        if self.disabled:
            return None
        path = endpoint.lstrip("/")
        if self._use_gh and not self._token:
            data, retry_http = self._get_via_gh(path)
            if not retry_http:
                return data
            self._use_gh = False
        return self._get_via_urllib(path)

    def _get_via_gh(self, path: str) -> Tuple[Optional[object], bool]:
        try:
            res = subprocess.run(
                [
                    "gh",
                    "api",
                    "-H",
                    "Accept: application/vnd.github+json",
                    "-H",
                    "X-GitHub-Api-Version: 2022-11-28",
                    path,
                ],
                cwd=str(ROOT),
                text=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                timeout=self._timeout,
                check=False,
            )
        except (subprocess.TimeoutExpired, OSError) as err:
            self.disabled = True
            self.last_error = str(err)
            return None, False

        if res.returncode == 0:
            try:
                return json.loads(res.stdout), False
            except json.JSONDecodeError as err:
                self.disabled = True
                self.last_error = f"invalid JSON from gh api: {err}"
                return None, False

        err_text = (res.stderr or res.stdout or "").strip()
        low = err_text.lower()
        if any(tok in low for tok in ("http 404", "http 422", '"status":"404"', '"status":"422"')):
            return None, False
        if any(
            tok in low
            for tok in ("gh auth login", "not logged", "http 401", "bad credentials")
        ):
            return None, True
        self.disabled = True
        self.last_error = err_text.splitlines()[0] if err_text else f"gh api exited {res.returncode}"
        return None, False

    def _get_via_urllib(self, path: str) -> Optional[object]:
        headers = {
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": "cometty-release-script",
        }
        if self._token:
            headers["Authorization"] = f"Bearer {self._token}"
        req = urllib.request.Request(
            f"https://api.github.com/{path}", headers=headers
        )
        try:
            with urllib.request.urlopen(req, timeout=self._timeout) as resp:
                raw = resp.read().decode("utf-8")
            return json.loads(raw)
        except urllib.error.HTTPError as err:
            if err.code in (404, 422):
                return None
            self.disabled = True
            self.last_error = f"HTTP {err.code}"
            return None
        except (
            urllib.error.URLError,
            TimeoutError,
            OSError,
            json.JSONDecodeError,
        ) as err:
            self.disabled = True
            self.last_error = str(err)
            return None


def _parse_github_commit_entries(
    entries: object,
) -> Dict[str, GitHubCommitMeta]:
    parsed: Dict[str, GitHubCommitMeta] = {}
    if not isinstance(entries, list):
        return parsed
    for item in entries:
        if not isinstance(item, dict):
            continue
        sha = item.get("sha")
        if not isinstance(sha, str) or not sha:
            continue
        author = item.get("author")
        login: Optional[str] = None
        author_type: Optional[str] = None
        if isinstance(author, dict):
            raw_login = author.get("login")
            if isinstance(raw_login, str) and raw_login.strip():
                login = raw_login.strip()
            raw_type = author.get("type")
            if isinstance(raw_type, str) and raw_type.strip():
                author_type = raw_type.strip()
        commit_obj = item.get("commit")
        git_name = ""
        git_email = ""
        if isinstance(commit_obj, dict):
            git_author = commit_obj.get("author")
            if isinstance(git_author, dict):
                if isinstance(git_author.get("name"), str):
                    git_name = git_author["name"].strip()
                if isinstance(git_author.get("email"), str):
                    git_email = git_author["email"].strip()
        is_bot = is_bot_identity(git_name, git_email, login, author_type)
        parsed[sha] = GitHubCommitMeta(
            login=login,
            is_bot=is_bot,
            author_email=git_email,
        )
    return parsed


def _select_associated_pr(
    pulls_data: object, owner: str, repo: str
) -> Optional[int]:
    if not isinstance(pulls_data, list):
        return None
    full_name = f"{owner}/{repo}".lower()
    merged: List[int] = []
    other: List[int] = []
    for item in pulls_data:
        if not isinstance(item, dict):
            continue
        num = item.get("number")
        if not isinstance(num, int) or isinstance(num, bool) or num <= 0:
            continue
        base = item.get("base")
        if isinstance(base, dict):
            base_repo = base.get("repo")
            if isinstance(base_repo, dict):
                repo_name = base_repo.get("full_name")
                if isinstance(repo_name, str) and repo_name.lower() != full_name:
                    continue
        if item.get("merged_at"):
            merged.append(num)
        else:
            other.append(num)
    if merged:
        return min(merged)
    if other:
        return min(other)
    return None


def fetch_github_commits(
    commits: Sequence[Commit],
    *,
    repo_url: Optional[str],
    base_sha: Optional[str],
    remote_head_sha: Optional[str],
    maintainer_logins: AbstractSet[str],
    maintainer_emails: AbstractSet[str],
    merge_prs: Mapping[str, MergePrInfo],
    api_get: Callable[[str], Optional[object]],
) -> Dict[str, GitHubCommitMeta]:
    """Fetch GitHub author logins (and PR numbers for rebase-merged commits)."""
    slug = parse_github_repo(repo_url)
    if slug is None or not remote_head_sha:
        return {}
    meaningful = [c for c in commits if not c.is_release_commit]
    if not meaningful:
        return {}

    owner, repo = slug
    results: Dict[str, GitHubCommitMeta] = {}

    if base_sha and base_sha != remote_head_sha:
        data = api_get(f"repos/{owner}/{repo}/compare/{base_sha}...{remote_head_sha}")
        if isinstance(data, dict):
            results.update(_parse_github_commit_entries(data.get("commits")))
    elif base_sha is None:
        data = api_get(
            f"repos/{owner}/{repo}/commits?sha={remote_head_sha}&per_page=100"
        )
        results.update(_parse_github_commit_entries(data))

    if not results:
        return results

    preliminary = resolve_commit_credits(
        meaningful,
        maintainer_logins=maintainer_logins,
        maintainer_emails=maintainer_emails,
        merge_prs=merge_prs,
        github_commits=results,
    )
    missing_pr_shas = [
        c.sha
        for c in meaningful
        if c.sha in preliminary
        and preliminary[c.sha].pr_number is None
        and c.sha in results
    ]

    for sha in missing_pr_shas[:MAX_GITHUB_PR_LOOKUPS]:
        pulls_data = api_get(f"repos/{owner}/{repo}/commits/{sha}/pulls")
        pr_num = _select_associated_pr(pulls_data, owner, repo)
        if pr_num is not None:
            meta = results[sha]
            results[sha] = GitHubCommitMeta(
                login=meta.login,
                is_bot=meta.is_bot,
                author_email=meta.author_email,
                pr_number=pr_num,
            )

    return results


def collect_commit_credits(
    commits: Sequence[Commit],
    *,
    prev_tag: Optional[str],
    to_ref: str,
    remote: str,
    repo_url: Optional[str],
    extra_maintainers: Sequence[str] = (),
    use_github: bool = True,
    remote_head_hint: Optional[str] = None,
    warn_fn: Optional[Callable[[str], None]] = None,
) -> Dict[str, CommitCredit]:
    """Collect local git and optional GitHub metadata to credit external commits."""
    meaningful = [c for c in commits if not c.is_release_commit]
    if not meaningful:
        return {}

    env_maintainers = os.environ.get("RELEASE_MAINTAINERS", "")
    spec_list = [*extra_maintainers]
    if env_maintainers:
        spec_list.append(env_maintainers)
    maintainer_logins, maintainer_emails = parse_maintainer_specs(spec_list)

    slug = parse_github_repo(repo_url)
    if slug is not None:
        maintainer_logins.add(slug[0].lower())
    maintainer_emails.update(collect_maintainer_emails(to_ref))

    merge_prs = collect_merge_pr_info(prev_tag, to_ref)

    github_commits: Dict[str, GitHubCommitMeta] = {}
    if use_github and slug is not None:
        to_sha = _resolve_commit_sha(to_ref)
        base_sha = _resolve_commit_sha(prev_tag) if prev_tag else None
        remote_head_sha = (
            resolve_remote_head_sha(
                to_sha, base_sha, remote, remote_head_hint=remote_head_hint
            )
            if to_sha
            else None
        )
        if remote_head_sha:
            client = GitHubClient()
            github_commits = fetch_github_commits(
                meaningful,
                repo_url=repo_url,
                base_sha=base_sha,
                remote_head_sha=remote_head_sha,
                maintainer_logins=maintainer_logins,
                maintainer_emails=maintainer_emails,
                merge_prs=merge_prs,
                api_get=client.get_json,
            )
            if client.disabled and client.last_error:
                msg = (
                    f"GitHub API lookup failed ({client.last_error}); "
                    "falling back to git author metadata"
                )
                if warn_fn is not None:
                    warn_fn(msg)
                else:
                    print(f"warning: {msg}", file=sys.stderr, flush=True)

    return resolve_commit_credits(
        meaningful,
        maintainer_logins=maintainer_logins,
        maintainer_emails=maintainer_emails,
        merge_prs=merge_prs,
        github_commits=github_commits,
    )


def read_tag_notes(tag: str) -> Optional[str]:
    ref = f"refs/tags/{tag}"
    type_res = run_git(
        "for-each-ref", "--format=%(objecttype)", ref, check=False
    )
    if type_res.returncode != 0 or not type_res.stdout.strip():
        return None
    body_res = run_git(
        "for-each-ref", "--format=%(contents:body)", ref, check=False
    )
    if body_res.returncode != 0:
        return None
    return extract_tag_notes(type_res.stdout, body_res.stdout)


def edit_notes_in_editor(notes: str) -> Optional[str]:
    editor_cmd = os.environ.get("VISUAL") or os.environ.get("EDITOR") or "vi"
    argv = shlex.split(editor_cmd)
    if not argv:
        raise ReleaseError("VISUAL/EDITOR is empty")
    with tempfile.NamedTemporaryFile(
        mode="w",
        encoding="utf-8",
        prefix="cometty-release-notes-",
        suffix=".md",
        delete=False,
    ) as tmp:
        tmp_path = Path(tmp.name)
        tmp.write(notes)
    try:
        res = subprocess.run([*argv, str(tmp_path)], check=False)
        if res.returncode != 0:
            raise ReleaseError(
                f"editor exited with status {res.returncode}: {editor_cmd}"
            )
        updated = tmp_path.read_text(encoding="utf-8").strip()
        if not updated:
            return None
        return updated + "\n"
    finally:
        tmp_path.unlink(missing_ok=True)


def watch_release_workflow(tag: str, ui: Reporter) -> None:
    if not shutil.which("gh"):
        ui.warn("`gh` not found; skipping --watch")
        return
    ui.info(f"waiting for release workflow for {tag}...")
    run_id: Optional[str] = None
    deadline = time.monotonic() + 30.0
    while time.monotonic() < deadline:
        res = run_cmd(
            [
                "gh",
                "run",
                "list",
                "--workflow",
                "release.yml",
                "--limit",
                "10",
                "--json",
                "databaseId,headBranch",
            ],
            check=False,
        )
        if res.returncode == 0 and res.stdout.strip():
            try:
                runs = json.loads(res.stdout)
            except json.JSONDecodeError:
                runs = []
            for run in runs:
                if run.get("headBranch") == tag and run.get("databaseId"):
                    run_id = str(run["databaseId"])
                    break
            if run_id:
                break
        time.sleep(2.0)

    if not run_id:
        ui.warn(
            f"release workflow for {tag} did not appear within 30s; "
            "check GitHub Actions directly"
        )
        return

    res = run_cmd(
        ["gh", "run", "watch", run_id, "--exit-status"],
        capture=False,
        check=False,
    )
    if res.returncode != 0:
        raise ReleaseError(
            f"release workflow run {run_id} failed (exit {res.returncode})"
        )


# ---------------------------------------------------------------------------
# Interactive version picker (stdlib-only inline TTY selector + fallback)
# ---------------------------------------------------------------------------

Key = Union[str, Tuple[str, str]]
MAX_CUSTOM_VERSION_LEN = 48


@dataclass(frozen=True)
class VersionOption:
    kind: str  # "major" | "minor" | "patch" | "other"
    label: str  # "Major" | "Minor" | "Patch" | "Other"
    version: Optional[str]
    badge: Optional[str] = None
    unavailable: Optional[str] = None


def build_version_options(
    current_ver: Tuple[int, int, int],
    effective_bump: str,
    hint: str,
    validate: Callable[[str], Optional[str]],
) -> Tuple[List[VersionOption], int]:
    """Build the 4 bump choices and return (options, initially_selected_index)."""
    options: List[VersionOption] = []
    initial_index = 0
    for idx, (kind, label) in enumerate(
        (("major", "Major"), ("minor", "Minor"), ("patch", "Patch"))
    ):
        ver = format_version(bump_version(current_ver, kind))
        badge = hint if kind == effective_bump else None
        if kind == effective_bump:
            initial_index = idx
        options.append(
            VersionOption(
                kind=kind,
                label=label,
                version=ver,
                badge=badge,
                unavailable=validate(ver),
            )
        )
    options.append(VersionOption(kind="other", label="Other", version=None))
    return options, initial_index


def decode_key(
    read_byte: Callable[[], bytes],
    has_more: Callable[[float], bool],
) -> Key:
    """Decode one keypress from a raw/cbreak byte stream."""
    b = read_byte()
    if not b:
        return "EOF"
    if b == b"\x03":
        return "SIGINT"
    if b == b"\x04":
        return "EOF"
    if b in (b"\r", b"\n"):
        return "ENTER"
    if b in (b"\x7f", b"\x08"):
        return "BACKSPACE"
    if b == b"\x01":
        return "HOME"
    if b == b"\x05":
        return "END"
    if b == b"\x15":
        return "CLEAR"
    if b == b"\x1b":
        if not has_more(0.05):
            return "ESC"
        nxt = read_byte()
        if not nxt:
            return "ESC"
        if nxt == b"[":
            seq = bytearray()
            for _ in range(32):
                if not has_more(0.02):
                    break
                ch = read_byte()
                if not ch:
                    break
                seq.extend(ch)
                if 0x40 <= ch[0] <= 0x7E:
                    break
            csi = seq.decode("ascii", errors="ignore")
            if not csi:
                return "IGNORE"
            final = csi[-1]
            params = csi[:-1]
            if params == "" or all(ch in "0123456789;" for ch in params):
                if final == "A":
                    return "UP"
                if final == "B":
                    return "DOWN"
                if final == "C":
                    return "RIGHT"
                if final == "D":
                    return "LEFT"
                if final == "H":
                    return "HOME"
                if final == "F":
                    return "END"
                if final == "~":
                    first_param = params.split(";", 1)[0]
                    if first_param == "3":
                        return "DELETE"
                    if first_param in ("1", "7"):
                        return "HOME"
                    if first_param in ("4", "8"):
                        return "END"
            return "IGNORE"
        if nxt == b"O":
            if not has_more(0.02):
                return "IGNORE"
            ch = read_byte()
            return {
                b"A": "UP",
                b"B": "DOWN",
                b"C": "RIGHT",
                b"D": "LEFT",
                b"H": "HOME",
                b"F": "END",
            }.get(ch, "IGNORE")
        if nxt in (b"\x7f", b"\x08"):
            return "CLEAR"
        return "IGNORE"

    code = b[0]
    if 0x20 <= code <= 0x7E:
        return ("CHAR", chr(code))
    # Drain remaining bytes of any UTF-8 multi-byte sequence so they aren't misread.
    if code >= 0xC0:
        extra = 1 if code < 0xE0 else (2 if code < 0xF0 else 3)
        for _ in range(extra):
            if not has_more(0.01):
                break
            read_byte()
    return "IGNORE"


@dataclass
class VersionPickerState:
    """Pure state machine for the inline 4-row version selector."""

    options: List[VersionOption]
    index: int
    custom_text: str = ""
    custom_cursor: int = 0
    error: Optional[str] = None

    @property
    def current_option(self) -> VersionOption:
        return self.options[self.index]

    @property
    def on_other(self) -> bool:
        return self.current_option.kind == "other"

    def handle_key(
        self, key: Key, validate: Callable[[str], Optional[str]]
    ) -> Optional[Tuple[str, str]]:
        """Process one decoded key; return (version, kind) on valid confirm."""
        if key == "SIGINT":
            raise KeyboardInterrupt
        if key in ("ESC", "EOF"):
            raise ReleaseError("aborted by user")
        if key == "IGNORE":
            return None

        if key == "UP":
            self.index = (self.index - 1) % len(self.options)
            self.error = None
            return None
        if key == "DOWN":
            self.index = (self.index + 1) % len(self.options)
            self.error = None
            return None

        if key == "ENTER":
            if self.on_other:
                candidate = self.custom_text.strip()
                if not candidate:
                    self.error = "enter a custom version in X.Y.Z format"
                    return None
                problem = validate(candidate)
                if problem:
                    self.error = problem
                    return None
                return (candidate, "custom")
            opt = self.current_option
            assert opt.version is not None
            problem = validate(opt.version)
            if problem:
                self.error = problem
                return None
            return (opt.version, opt.kind)

        if self.on_other:
            if key == "LEFT":
                if self.custom_cursor > 0:
                    self.custom_cursor -= 1
                self.error = None
            elif key == "RIGHT":
                if self.custom_cursor < len(self.custom_text):
                    self.custom_cursor += 1
                self.error = None
            elif key == "HOME":
                self.custom_cursor = 0
                self.error = None
            elif key == "END":
                self.custom_cursor = len(self.custom_text)
                self.error = None
            elif key == "BACKSPACE":
                if self.custom_cursor > 0:
                    self.custom_text = (
                        self.custom_text[: self.custom_cursor - 1]
                        + self.custom_text[self.custom_cursor :]
                    )
                    self.custom_cursor -= 1
                self.error = None
            elif key == "DELETE":
                if self.custom_cursor < len(self.custom_text):
                    self.custom_text = (
                        self.custom_text[: self.custom_cursor]
                        + self.custom_text[self.custom_cursor + 1 :]
                    )
                self.error = None
            elif key == "CLEAR":
                self.custom_text = ""
                self.custom_cursor = 0
                self.error = None
            elif isinstance(key, tuple) and key[0] == "CHAR":
                ch = key[1]
                if ch != " " and len(self.custom_text) < MAX_CUSTOM_VERSION_LEN:
                    self.custom_text = (
                        self.custom_text[: self.custom_cursor]
                        + ch
                        + self.custom_text[self.custom_cursor :]
                    )
                    self.custom_cursor += 1
                    self.error = None
            return None

        if isinstance(key, tuple) and key[0] == "CHAR":
            ch = key[1]
            if ch == "k":
                self.index = (self.index - 1) % len(self.options)
                self.error = None
            elif ch == "j":
                self.index = (self.index + 1) % len(self.options)
                self.error = None
            elif ch == "q":
                raise ReleaseError("aborted by user")
            elif ch in ("1", "2", "3", "4"):
                target = int(ch) - 1
                if target < len(self.options):
                    self.index = target
                    self.error = None
        return None

    def render_lines(
        self, current_str: str, palette: Palette, max_width: int = 84
    ) -> List[str]:
        """Render the picker as single-row lines capped to `max_width`."""
        c = palette
        lines: List[str] = [
            f"  {c.bold}Next version{c.reset} {c.dim}(current {current_str}){c.reset}:"
        ]
        for idx, opt in enumerate(self.options):
            num = idx + 1
            selected = idx == self.index
            if opt.kind == "other":
                if selected:
                    before = self.custom_text[: self.custom_cursor]
                    after = self.custom_text[self.custom_cursor :]
                    if c.enabled:
                        if after:
                            field = (
                                f"{c.bold}{before}{c.reverse}{after[0]}"
                                f"{c.no_reverse}{after[1:]}{c.reset}"
                            )
                        elif before:
                            field = (
                                f"{c.bold}{before}{c.reverse} "
                                f"{c.no_reverse}{c.reset}"
                            )
                        else:
                            field = (
                                f"{c.reverse} {c.no_reverse}"
                                f"{c.dim}X.Y.Z{c.reset}"
                            )
                    else:
                        if self.custom_text:
                            field = f"{before}|{after}"
                        else:
                            field = "| (X.Y.Z)"
                    line = (
                        f"  {c.cyan}{c.bold}▸ {num}. {opt.label}:{c.reset} "
                        f"{field}"
                    )
                else:
                    detail = (
                        self.custom_text
                        if self.custom_text
                        else f"{c.dim}custom (X.Y.Z){c.reset}"
                    )
                    line = f"    {c.dim}{num}.{c.reset} {opt.label}: {detail}"
            else:
                badge_part = f"  {c.dim}({opt.badge}){c.reset}" if opt.badge else ""
                if opt.unavailable:
                    short_note = (
                        "tag exists"
                        if "tag" in opt.unavailable.lower()
                        else "unavailable"
                    )
                    if selected:
                        line = (
                            f"  {c.cyan}{c.bold}▸ {num}. {opt.label}{c.reset}  "
                            f"{c.dim}{opt.version}{c.reset}{badge_part}  "
                            f"{c.red}({short_note}){c.reset}"
                        )
                    else:
                        line = (
                            f"    {c.dim}{num}.{c.reset} {opt.label}  "
                            f"{c.dim}{opt.version}{c.reset}{badge_part}  "
                            f"{c.dim}{c.red}({short_note}){c.reset}"
                        )
                elif selected:
                    line = (
                        f"  {c.cyan}{c.bold}▸ {num}. {opt.label}  "
                        f"{opt.version}{c.reset}{badge_part}"
                    )
                else:
                    line = (
                        f"    {c.dim}{num}.{c.reset} {opt.label}  "
                        f"{opt.version}{badge_part}"
                    )
            lines.append(line)

        if self.on_other:
            hint_line = (
                f"  {c.dim}Type X.Y.Z · ↑/↓ to switch · "
                f"Enter to confirm · Esc to abort{c.reset}"
            )
        else:
            hint_line = (
                f"  {c.dim}↑/↓ or 1-4 to choose · "
                f"Enter to confirm · Esc to abort{c.reset}"
            )
        lines.append(hint_line)

        if self.error:
            lines.append(f"  {c.red}{c.bold}error:{c.reset} {self.error}")

        return [_truncate_ansi(line, max_width) for line in lines]


def _can_use_tty_picker() -> bool:
    return (
        termios is not None
        and tty is not None
        and select is not None
        and sys.stdin.isatty()
        and sys.stdout.isatty()
        and os.environ.get("TERM") != "dumb"
    )


def select_version_tty(
    current_str: str,
    options: List[VersionOption],
    initial_index: int,
    palette: Palette,
    validate: Callable[[str], Optional[str]],
    *,
    stdin_fd: Optional[int] = None,
    out: Optional[TextIO] = None,
    width_fn: Optional[Callable[[], int]] = None,
) -> Tuple[str, str]:
    """Run the inline arrow-key version selector on a real POSIX TTY."""
    assert termios is not None and tty is not None and select is not None
    fd = sys.stdin.fileno() if stdin_fd is None else stdin_fd
    stream = sys.stdout if out is None else out
    get_width = (
        width_fn
        if width_fn is not None
        else lambda: max(20, shutil.get_terminal_size((84, 24)).columns - 1)
    )

    def read_byte() -> bytes:
        return os.read(fd, 1)

    def has_more(timeout: float) -> bool:
        ready, _, _ = select.select([fd], [], [], timeout)
        return bool(ready)

    state = VersionPickerState(options=options, index=initial_index)
    old_attrs = termios.tcgetattr(fd)
    prev_lines = 0
    try:
        tty.setcbreak(fd)
        stream.write("\033[?25l")
        while True:
            lines = state.render_lines(
                current_str, palette, max_width=get_width()
            )
            buf: List[str] = []
            if prev_lines > 0:
                buf.append(f"\033[{prev_lines}A")
            for line in lines:
                buf.append(f"\r\033[2K{line}\n")
            if len(lines) < prev_lines:
                buf.append("\r\033[J")
            stream.write("".join(buf))
            stream.flush()
            prev_lines = len(lines)

            key = decode_key(read_byte, has_more)
            result = state.handle_key(key, validate)
            if result is not None:
                if prev_lines > 0:
                    stream.write(f"\033[{prev_lines}A\r\033[J")
                    stream.flush()
                return result
    finally:
        termios.tcsetattr(fd, termios.TCSADRAIN, old_attrs)
        stream.write("\033[?25h")
        stream.flush()


def select_version_fallback(
    current_str: str,
    options: List[VersionOption],
    initial_index: int,
    palette: Palette,
    validate: Callable[[str], Optional[str]],
    *,
    input_fn: Callable[[str], str] = input,
    print_fn: Optional[Callable[[str], None]] = None,
    error_fn: Optional[Callable[[str], None]] = None,
) -> Tuple[str, str]:
    """Numbered fallback prompt when TERM=dumb or termios is unavailable."""
    c = palette
    emit = print_fn if print_fn is not None else lambda s: print(s, flush=True)
    emit_err = (
        error_fn
        if error_fn is not None
        else lambda msg: print(
            f"  {c.red}{c.bold}error:{c.reset} {msg}",
            file=sys.stderr,
            flush=True,
        )
    )
    emit(f"  {c.bold}Next version{c.reset} {c.dim}(current {current_str}){c.reset}:")
    for idx, opt in enumerate(options):
        num = idx + 1
        if opt.kind == "other":
            emit(f"    {num}. {opt.label}: custom (X.Y.Z)")
        else:
            suffix = f" ({opt.badge})" if opt.badge else ""
            if opt.unavailable:
                short_note = (
                    "tag exists"
                    if "tag" in opt.unavailable.lower()
                    else "unavailable"
                )
                suffix += f" ({short_note})"
            emit(f"    {num}. {opt.label}  {opt.version}{suffix}")

    default_num = initial_index + 1
    while True:
        try:
            answer = input_fn(
                f"  {c.bold}Choose{c.reset} [1-{len(options)}] or X.Y.Z "
                f"[{c.cyan}{default_num}{c.reset}]: "
            ).strip()
        except EOFError:
            print(file=sys.stderr)
            raise ReleaseError("aborted: no version entered")

        if not answer:
            chosen = options[initial_index]
            assert chosen.version is not None
            candidate, chosen_kind = chosen.version, chosen.kind
        elif answer.isdigit() and 1 <= int(answer) <= len(options):
            chosen = options[int(answer) - 1]
            if chosen.kind == "other":
                try:
                    custom = input_fn(
                        f"  {c.bold}Custom version{c.reset} "
                        f"(current {current_str}): "
                    ).strip()
                except EOFError:
                    print(file=sys.stderr)
                    raise ReleaseError("aborted: no version entered")
                if not custom:
                    continue
                candidate, chosen_kind = custom, "custom"
            else:
                assert chosen.version is not None
                candidate, chosen_kind = chosen.version, chosen.kind
        else:
            candidate, chosen_kind = answer, "custom"

        problem = validate(candidate)
        if not problem:
            return (candidate, chosen_kind)
        emit_err(problem)


def prompt_next_version(
    current_ver: Tuple[int, int, int],
    current_str: str,
    effective_bump: str,
    hint: str,
    ui: Reporter,
    validate: Callable[[str], Optional[str]],
) -> Tuple[str, str]:
    """Prompt interactively for the next release version."""
    options, initial_index = build_version_options(
        current_ver, effective_bump, hint, validate
    )
    if _can_use_tty_picker():
        return select_version_tty(
            current_str, options, initial_index, ui.c, validate
        )
    return select_version_fallback(
        current_str,
        options,
        initial_index,
        ui.c,
        validate,
        error_fn=ui.error,
    )


# ---------------------------------------------------------------------------
# Subcommand: changelog
# ---------------------------------------------------------------------------


def build_changelog_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="release.py changelog",
        description="Generate Conventional Commits release notes from git history.",
    )
    parser.add_argument(
        "--from",
        dest="from_tag",
        help="starting tag (default: latest reachable canonical vX.Y.Z tag)",
    )
    parser.add_argument(
        "--to",
        dest="to_ref",
        default="HEAD",
        help="ending git ref (default: HEAD)",
    )
    parser.add_argument(
        "--version",
        dest="version",
        help="target X.Y.Z version for the compare link",
    )
    parser.add_argument(
        "--from-tag",
        dest="annotated_tag",
        help="read notes from annotated tag TAG if present, else generate for TAG",
    )
    parser.add_argument(
        "--all-tags",
        action="store_true",
        help=f"build the whole {CHANGELOG_FILE} from every canonical vX.Y.Z tag "
        "(annotated tag notes, else generated from history); needs --output",
    )
    parser.add_argument(
        "--remote",
        default="origin",
        help="git remote used to infer the repository URL (default: origin)",
    )
    parser.add_argument(
        "--repo-url",
        help="override repository base URL (e.g. https://github.com/owner/repo)",
    )
    parser.add_argument(
        "--maintainer",
        action="append",
        default=[],
        help="additional maintainer GitHub login or email to exclude from external credit (repeatable)",
    )
    parser.add_argument(
        "--no-github",
        action="store_true",
        help="skip GitHub API contributor/PR lookups and rely only on git metadata",
    )
    parser.add_argument(
        "-o",
        "--output",
        help="write notes to PATH instead of stdout",
    )
    parser.add_argument(
        "--raw",
        action="store_true",
        help="emit raw Markdown even when writing to an interactive terminal",
    )
    return parser


def build_all_tags_changelog(repo_url: Optional[str]) -> str:
    """The whole changelog from every canonical `vX.Y.Z` tag, newest first.

    Annotated tags contribute the notes that were published with them; a
    lightweight tag gets notes generated from the commits since the tag
    before it (no GitHub lookups, so the result is reproducible offline).
    """
    res = run_git("tag", "--list", "v*", check=False)
    tags = [t for t in res.stdout.split() if parse_tag(t) is not None]
    entries: List[Tuple[str, str, str]] = []
    for tag in tags:
        notes = read_tag_notes(tag)
        if notes is None:
            version = parse_tag(tag)
            prev = select_previous_tag(tags, exclude_tag=tag, max_version=version)
            commits = collect_commits(prev, tag)
            notes = render_changelog(commits, prev, tag, repo_url)
        date = run_git(
            "log", "-1", "--format=%cs", f"refs/tags/{tag}^{{commit}}"
        ).stdout.strip()
        entries.append((tag[1:], date, notes))
    return render_full_changelog(entries)


def run_changelog(argv: Sequence[str]) -> int:
    args = build_changelog_parser().parse_args(argv)
    os.chdir(ROOT)

    if not shutil.which("git"):
        raise ReleaseError("git not found")

    if args.all_tags:
        if not args.output:
            raise ReleaseError("--all-tags needs --output")
        repo_url = resolve_repo_url(args.remote, args.repo_url)
        text = build_all_tags_changelog(repo_url)
        out_path = Path(args.output)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(text, encoding="utf-8")
        return 0

    notes: Optional[str] = None
    card_title = "Release Notes"
    if args.annotated_tag:
        card_title = f"Release Notes · {args.annotated_tag}"
        notes = read_tag_notes(args.annotated_tag)

    if notes is None:
        to_ref = args.annotated_tag or args.to_ref
        target_version: Optional[Tuple[int, int, int]] = None
        target_ref: Optional[str] = None
        exclude_tag: Optional[str] = None

        if args.version:
            target_version = parse_version(args.version)
            if target_version is None:
                raise ReleaseError(
                    f"version must be canonical X.Y.Z: {args.version}"
                )
            target_ref = f"v{args.version}"
            exclude_tag = target_ref
        elif args.annotated_tag:
            target_version = parse_tag(args.annotated_tag)
            target_ref = args.annotated_tag
            exclude_tag = args.annotated_tag
        elif parse_tag(to_ref) is not None:
            target_version = parse_tag(to_ref)
            target_ref = to_ref
            exclude_tag = to_ref
        else:
            target_ref = to_ref

        if target_ref:
            card_title = f"Release Notes · {target_ref}"

        prev_tag = args.from_tag or find_previous_tag(
            to_ref,
            exclude_tag=exclude_tag,
            max_version=target_version,
        )
        commits = collect_commits(prev_tag, to_ref)
        repo_url = resolve_repo_url(args.remote, args.repo_url)
        credits = collect_commit_credits(
            commits,
            prev_tag=prev_tag,
            to_ref=to_ref,
            remote=args.remote,
            repo_url=repo_url,
            extra_maintainers=args.maintainer,
            use_github=not args.no_github,
        )
        notes = render_changelog(
            commits, prev_tag, target_ref, repo_url, credits=credits
        )

    if args.output:
        out_path = Path(args.output)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(notes, encoding="utf-8")
    elif sys.stdout.isatty() and not args.raw:
        palette = Palette()
        width = terminal_width()
        rendered = render_markdown_ansi(
            notes, palette, width=max(36, width - 4)
        )
        print(
            render_card(
                card_title,
                rendered,
                palette,
                width=width,
                indent="",
            )
        )
    else:
        sys.stdout.write(notes)
    return 0


# ---------------------------------------------------------------------------
# Subcommand: manifest
# ---------------------------------------------------------------------------


def _is_https_url(url: str) -> bool:
    """Match `src/update/release.rs::is_https` plus printable non-space ASCII."""
    if not url or not all(0x21 <= ord(ch) <= 0x7E for ch in url):
        return False
    if not url[:8].lower() == "https://":
        return False
    rest = url[8:]
    authority = re.split(r"[/?#]", rest, maxsplit=1)[0]
    host = authority.rsplit("@", 1)[-1]
    return bool(host) and not host.startswith(":")


def build_release_manifest(
    version: str,
    archive_size: int,
    checksum_size: int,
    repo_url: str,
) -> Dict[str, object]:
    """Build the `schema: 1` `latest.json` manifest consumed by `src/update/`."""
    if parse_version(version) is None:
        raise ReleaseError(f"version must be canonical X.Y.Z: {version}")
    repo = repo_url.strip().rstrip("/")
    if not _is_https_url(repo):
        raise ReleaseError(f"repo URL must use https: {repo_url!r}")
    if archive_size <= 0 or archive_size > ARCHIVE_CAP:
        raise ReleaseError(
            f"archive size {archive_size} out of range (1..={ARCHIVE_CAP})"
        )
    if checksum_size <= 0 or checksum_size > CHECKSUM_CAP:
        raise ReleaseError(
            f"checksum size {checksum_size} out of range (1..={CHECKSUM_CAP})"
        )

    tag = f"v{version}"
    archive_name = f"Cometty-{version}-macos-universal.zip"
    checksum_name = f"{archive_name}.sha256"
    download_base = f"{repo}/releases/download/{tag}"

    return {
        "schema": MANIFEST_SCHEMA,
        "version": version,
        "page_url": f"{repo}/releases/tag/{tag}",
        "assets": [
            {
                "name": archive_name,
                "size": archive_size,
                "url": f"{download_base}/{archive_name}",
            },
            {
                "name": checksum_name,
                "size": checksum_size,
                "url": f"{download_base}/{checksum_name}",
            },
        ],
    }


def build_manifest_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="release.py manifest",
        description="Generate the latest.json update manifest for a release.",
    )
    parser.add_argument(
        "--version",
        required=True,
        help="canonical X.Y.Z release version",
    )
    parser.add_argument(
        "--dist-dir",
        default="dist",
        help="directory holding the built release archive and .sha256 (default: dist)",
    )
    parser.add_argument(
        "--remote",
        default="origin",
        help="git remote used to infer the repository URL (default: origin)",
    )
    parser.add_argument(
        "--repo-url",
        help="override repository base URL (e.g. https://github.com/owner/repo)",
    )
    parser.add_argument(
        "-o",
        "--output",
        help="write manifest JSON to PATH instead of stdout",
    )
    return parser


def run_manifest(argv: Sequence[str]) -> int:
    args = build_manifest_parser().parse_args(argv)
    if parse_version(args.version) is None:
        raise ReleaseError(f"version must be canonical X.Y.Z: {args.version}")

    dist_dir = Path(args.dist_dir)
    if not dist_dir.is_absolute():
        dist_dir = Path.cwd() / dist_dir
    out_path: Optional[Path] = None
    if args.output:
        out_path = Path(args.output)
        if not out_path.is_absolute():
            out_path = Path.cwd() / out_path

    repo_url = resolve_repo_url(args.remote, args.repo_url)
    if not repo_url:
        raise ReleaseError(
            "could not determine repository URL; pass --repo-url https://github.com/owner/repo"
        )

    archive_name = f"Cometty-{args.version}-macos-universal.zip"
    checksum_name = f"{archive_name}.sha256"
    archive_path = dist_dir / archive_name
    checksum_path = dist_dir / checksum_name
    if not archive_path.is_file():
        raise ReleaseError(f"release archive not found: {archive_path}")
    if not checksum_path.is_file():
        raise ReleaseError(f"release checksum not found: {checksum_path}")

    manifest = build_release_manifest(
        version=args.version,
        archive_size=archive_path.stat().st_size,
        checksum_size=checksum_path.stat().st_size,
        repo_url=repo_url,
    )
    rendered = json.dumps(manifest, indent=2) + "\n"
    if out_path is not None:
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(rendered, encoding="utf-8")
    else:
        sys.stdout.write(rendered)
    return 0


# ---------------------------------------------------------------------------
# Main command: release
# ---------------------------------------------------------------------------


def build_release_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="release.py",
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    bump_group = parser.add_mutually_exclusive_group()
    bump_group.add_argument(
        "--bump",
        choices=("auto", "patch", "minor", "major"),
        default=None,
        help="version increment to suggest (default: auto)",
    )
    bump_group.add_argument(
        "--version",
        default=None,
        help="release X.Y.Z without prompting for the version",
    )
    parser.add_argument(
        "--remote",
        default="origin",
        help="remote the branch must match and receive the push (default: origin)",
    )
    parser.add_argument(
        "--allow-branch",
        action="store_true",
        help="allow releasing from a branch other than the default branch",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="run checks and print changelog + plan without modifying anything",
    )
    parser.add_argument(
        "--no-verify",
        action="store_true",
        help="skip `make verify` (Cargo.lock is still refreshed)",
    )
    parser.add_argument(
        "--maintainer",
        action="append",
        default=[],
        help="additional maintainer GitHub login or email to exclude from external credit (repeatable)",
    )
    parser.add_argument(
        "--no-github",
        action="store_true",
        help="skip GitHub API contributor/PR lookups and rely only on git metadata",
    )
    parser.add_argument(
        "-y",
        "--yes",
        action="store_true",
        help="skip the final confirmation prompt",
    )
    parser.add_argument(
        "--watch",
        action="store_true",
        help="after pushing, watch the GitHub Actions release workflow with `gh`",
    )
    return parser


def run_release(argv: Sequence[str]) -> int:
    args = build_release_parser().parse_args(argv)
    os.chdir(ROOT)

    cargo_bin = os.environ.get("CARGO", "cargo")
    make_bin = os.environ.get("MAKE", "make")

    for tool in ("git", cargo_bin):
        if not shutil.which(tool):
            raise ReleaseError(f"{tool} not found")

    cargo_toml_path = ROOT / "Cargo.toml"
    cargo_lock_path = ROOT / "Cargo.lock"
    changelog_path = ROOT / CHANGELOG_FILE
    changelog_before: Optional[str] = (
        changelog_path.read_text(encoding="utf-8")
        if changelog_path.exists()
        else None
    )
    cargo_text = cargo_toml_path.read_text(encoding="utf-8")
    current_str = read_cargo_version(cargo_text)
    if not current_str:
        raise ReleaseError("could not read [package] version from Cargo.toml")
    current_ver = parse_version(current_str)
    if current_ver is None:
        raise ReleaseError(
            f"Cargo.toml version is not canonical X.Y.Z: {current_str}"
        )

    remote = args.remote
    branch_res = run_git("symbolic-ref", "--quiet", "--short", "HEAD", check=False)
    branch = branch_res.stdout.strip()

    ui = Reporter(total_steps=6, dry_run=args.dry_run)
    ui.banner(current_str, branch or "(detached)", remote)

    # 1. Working tree & branch
    ui.step("Checking the working tree")
    if branch_res.returncode != 0 or not branch:
        raise ReleaseError("HEAD is detached; check out a branch before releasing")

    default_branch = default_branch_for_remote(remote)
    if branch != default_branch and not args.allow_branch:
        ui.refuse(
            f"on branch {branch} (expected {default_branch}); "
            f"switch to {default_branch} or pass --allow-branch"
        )

    dirty = run_git("status", "--porcelain").stdout.rstrip("\r\n")
    if dirty:
        indented = "\n".join(f"      {line}" for line in dirty.splitlines())
        ui.refuse(
            f"uncommitted changes; commit, stash, or remove them first:\n{indented}"
        )
    else:
        head_short = run_git("rev-parse", "--short", "HEAD").stdout.strip()
        ui.ok(f"on {branch} at {head_short}, nothing uncommitted")

    # 2. Remote comparison & tag sync
    ui.step(f"Comparing {branch} with {remote}")
    remote_tags: Set[str] = set()
    remote_sha = ""
    if run_git("remote", "get-url", remote, check=False).returncode != 0:
        ui.refuse(f"no remote named {remote}")
    else:
        ls_res = run_git(
            "ls-remote",
            "--refs",
            remote,
            f"refs/heads/{branch}",
            "refs/tags/*",
            check=False,
        )
        if ls_res.returncode != 0:
            ui.refuse(f"could not reach {remote}")
        else:
            for line in ls_res.stdout.splitlines():
                parts = line.split()
                if len(parts) < 2:
                    continue
                sha, ref = parts[0], parts[1]
                if ref.startswith("refs/tags/"):
                    remote_tags.add(ref)
                elif ref == f"refs/heads/{branch}":
                    remote_sha = sha

            fetch_tags = run_git(
                "fetch", "--quiet", "--tags", remote, check=False
            )
            if fetch_tags.returncode != 0:
                ui.warn(f"could not fetch tags from {remote}")

            if not remote_sha:
                ui.warn(
                    f"{remote} has no {branch} branch yet; the push will create it"
                )
            else:
                fetch_branch = run_git(
                    "fetch", "--quiet", remote, f"refs/heads/{branch}", check=False
                )
                if fetch_branch.returncode != 0:
                    ui.refuse(f"could not fetch {branch} from {remote}")
                else:
                    counts_out = run_git(
                        "rev-list",
                        "--left-right",
                        "--count",
                        f"{remote_sha}...HEAD",
                    ).stdout.split()
                    behind, ahead = int(counts_out[0]), int(counts_out[1])
                    if behind and ahead:
                        ui.refuse(
                            f"{branch} has diverged from {remote}/{branch} "
                            f"({ahead} local, {behind} remote commits); "
                            "rebase or merge first"
                        )
                    elif behind:
                        ui.refuse(
                            f"{branch} is {behind} commit(s) behind "
                            f"{remote}/{branch}; pull first"
                        )
                    elif ahead:
                        ui.warn(
                            f"{ahead} local commit(s) not on {remote} yet "
                            "will be pushed with the release"
                        )
                    else:
                        ui.ok(f"{branch} is up to date with {remote}/{branch}")

    # 3. Review release notes, choose version, and confirm
    ui.step("Review release & confirm")
    prev_tag = find_previous_tag("HEAD")
    commits = collect_commits(prev_tag, "HEAD")
    meaningful_commits = [c for c in commits if not c.is_release_commit]
    if not meaningful_commits:
        since = f"since {prev_tag}" if prev_tag else "on this branch"
        ui.refuse(f"no commits {since}; nothing to release")

    auto_bump, commit_summary = suggest_bump(current_ver, commits)
    bump_mode = args.bump or "auto"
    effective_bump = auto_bump if bump_mode == "auto" else bump_mode
    suggested = format_version(bump_version(current_ver, effective_bump))

    repo_url = resolve_repo_url(remote)
    credits = collect_commit_credits(
        commits,
        prev_tag=prev_tag,
        to_ref="HEAD",
        remote=remote,
        repo_url=repo_url,
        extra_maintainers=args.maintainer,
        use_github=not args.no_github,
        remote_head_hint=remote_sha or None,
        warn_fn=ui.warn,
    )
    since_label = f"since {prev_tag}" if prev_tag else "from initial history"
    ui.ok(f"{len(meaningful_commits)} commit(s) {since_label}: {commit_summary}")

    preview_target = f"v{args.version or suggested}"
    preview_notes = render_changelog(
        commits, prev_tag, preview_target, repo_url, credits=credits
    )
    ui.markdown_card(f"Release Notes · {preview_target}", preview_notes)
    print(flush=True)

    def version_problem(candidate: str) -> Optional[str]:
        parsed = parse_version(candidate)
        if parsed is None:
            return (
                f"version must be canonical X.Y.Z without leading zeros: "
                f"{candidate}"
            )
        if parsed <= current_ver:
            return f"new version {candidate} must be greater than {current_str}"
        if (
            run_git(
                "rev-parse",
                "-q",
                "--verify",
                f"refs/tags/v{candidate}",
                check=False,
            ).returncode
            == 0
        ):
            return f"tag already exists locally: v{candidate}"
        if f"refs/tags/v{candidate}" in remote_tags:
            return f"{remote} already has tag v{candidate}"
        return None

    c = ui.c
    if args.version is not None:
        new_version = args.version
        problem = version_problem(new_version)
        if problem:
            raise ReleaseError(problem)
    elif not sys.stdin.isatty():
        if args.dry_run:
            new_version = suggested
            problem = version_problem(new_version)
            if problem:
                ui.refuse(problem)
            ui.info(f"non-interactive dry run: using suggested {new_version}")
        else:
            raise ReleaseError(
                "no terminal to ask for the version; pass --version X.Y.Z --yes "
                "(make: RELEASE_VERSION=X.Y.Z RELEASE_YES=1)"
            )
    else:
        hint = (
            f"auto: {effective_bump}"
            if bump_mode == "auto"
            else f"--bump {effective_bump}"
        )
        new_version, chosen_kind = prompt_next_version(
            current_ver,
            current_str,
            effective_bump,
            hint,
            ui,
            version_problem,
        )
        if not args.dry_run and not args.yes:
            ui.ok(f"Next version: {new_version} ({chosen_kind})")

    tag = f"v{new_version}"
    notes = render_changelog(commits, prev_tag, tag, repo_url, credits=credits)
    verify_plan = (
        "skip make verify (--no-verify)" if args.no_verify else "run make verify"
    )

    if args.dry_run:
        ui.ok(f"releasing {tag} (from {current_str})")
        print(
            f"\n  {c.yellow}{c.bold}Dry run:{c.reset} nothing was changed. "
            "A real release would:",
            flush=True,
        )
        print(f"    • update Cargo.toml and Cargo.lock to {new_version}")
        print(f"    • add {new_version} to {CHANGELOG_FILE}")
        print(f"    • {verify_plan}")
        print(
            f'    • commit "chore: release {tag}" on {branch} and create '
            f"annotated tag {tag} with the release notes above"
        )
        print(
            f"    • push {branch} and {tag} atomically to {remote} "
            "(publishing directly to GitHub Releases & auto-updater)",
            flush=True,
        )
        return 0

    if not args.yes:
        if not sys.stdin.isatty():
            raise ReleaseError(
                "no terminal to confirm release; pass --yes "
                "(make: RELEASE_YES=1)"
            )
        print(flush=True)
        ui.info(
            f"{c.dim}Release:{c.reset} {c.bold}{current_str} -> {new_version}{c.reset} "
            f"(tag {c.cyan}{tag}{c.reset})"
        )
        ui.info(
            f"{c.dim}Target:{c.reset}  {branch} -> {remote} ({verify_plan})"
        )
        ui.info(
            f"{c.dim}Publish:{c.reset} direct "
            "(GitHub Release goes live & reaches the auto-updater once CI finishes)"
        )
        while True:
            try:
                reply = input(
                    f"  {c.bold}Proceed?{c.reset} [y/N/e (e = edit notes)]: "
                ).strip().lower()
            except EOFError:
                print(file=sys.stderr)
                raise ReleaseError("aborted by user")
            if reply in ("y", "yes"):
                break
            if reply in ("e", "edit"):
                edited = edit_notes_in_editor(notes)
                if edited is None:
                    ui.warn("release notes were empty; keeping previous notes")
                else:
                    notes = edited
                    ui.markdown_card(f"Release Notes · {tag} (edited)", notes)
                    print(flush=True)
                continue
            if reply in ("", "n", "no"):
                raise ReleaseError("aborted by user")
            ui.error("enter y to release, e to edit notes, or n to abort")
    else:
        ui.ok(f"releasing {tag} (from {current_str}) — confirmed (--yes)")

    # 4-6. Mutate, verify, commit, tag, push (with rollback before commit)
    modified = False
    committed = False
    try:
        ui.step("Updating Cargo.toml and Cargo.lock")
        modified = True
        updated_cargo = replace_cargo_version(cargo_text, new_version)
        cargo_toml_path.write_text(updated_cargo, encoding="utf-8")
        actual = read_cargo_version(cargo_toml_path.read_text(encoding="utf-8"))
        if actual != new_version:
            raise ReleaseError(f"failed to update Cargo.toml to {new_version}")
        ui.ok(f"Cargo.toml: {current_str} -> {new_version}")

        lock_cmd = [cargo_bin, "update", "--workspace", "--offline", "--quiet"]
        lock_res = run_cmd(lock_cmd, capture=True, check=False)
        if lock_res.returncode != 0:
            detail = lock_res.stderr.strip() or lock_res.stdout.strip()
            raise ReleaseError(
                f"failed to refresh Cargo.lock via {' '.join(lock_cmd)}: {detail}"
            )
        lock_version = read_lock_version(
            cargo_lock_path.read_text(encoding="utf-8")
        )
        if lock_version != new_version:
            raise ReleaseError(
                f"Cargo.lock did not update to {new_version} "
                f"(found: {lock_version or 'none'})"
            )
        ui.ok("Cargo.lock refreshed (offline)")

        ui.step(f"Adding {new_version} to {CHANGELOG_FILE}")
        changelog_text = prepend_changelog(
            changelog_before,
            new_version,
            datetime.date.today().isoformat(),
            notes,
        )
        changelog_path.write_text(changelog_text, encoding="utf-8")
        ui.ok(f"{CHANGELOG_FILE}: added {new_version}")

        ui.step("Verifying")
        if args.no_verify:
            ui.warn("skipped (--no-verify)")
        else:
            if not shutil.which(make_bin):
                raise ReleaseError(f"{make_bin} not found")
            verify_res = run_cmd(
                [make_bin, "verify"], capture=False, check=False
            )
            if verify_res.returncode != 0:
                raise ReleaseError("make verify failed")
            ui.ok("make verify passed")

        ui.step("Committing, tagging, and pushing")
        run_git("add", "--", "Cargo.toml", "Cargo.lock", CHANGELOG_FILE)
        commit_res = run_git(
            "commit", "-q", "-m", f"chore: release {tag}", check=False
        )
        if commit_res.returncode != 0:
            detail = commit_res.stderr.strip() or commit_res.stdout.strip()
            raise ReleaseError(f"git commit failed: {detail}")
        committed = True

        tag_msg = format_tag_message(tag, notes)
        with tempfile.NamedTemporaryFile(
            mode="w",
            encoding="utf-8",
            prefix="cometty-tag-msg-",
            suffix=".txt",
            delete=False,
        ) as tag_tmp:
            tag_tmp_path = Path(tag_tmp.name)
            tag_tmp.write(tag_msg)
        try:
            tag_res = run_git(
                "tag",
                "-a",
                "--cleanup=verbatim",
                tag,
                "-F",
                str(tag_tmp_path),
                check=False,
            )
        finally:
            tag_tmp_path.unlink(missing_ok=True)
        if tag_res.returncode != 0:
            detail = tag_res.stderr.strip() or tag_res.stdout.strip()
            raise ReleaseError(
                f"git tag failed: {detail}\n"
                "    undo commit: git reset --keep HEAD~1"
            )

        commit_sha = run_git("rev-parse", "--short", "HEAD").stdout.strip()
        ui.ok(f'committed {commit_sha} "chore: release {tag}" and tagged {tag}')

        push_res = run_git(
            "push",
            "--atomic",
            remote,
            f"HEAD:refs/heads/{branch}",
            f"refs/tags/{tag}",
            capture=False,
            check=False,
        )
        if push_res.returncode != 0:
            raise ReleaseError(
                f"push failed; the release commit and {tag} are still local.\n"
                f"    retry: git push --atomic {remote} "
                f"HEAD:refs/heads/{branch} refs/tags/{tag}\n"
                f"    undo:  git tag -d {tag} && git reset --keep HEAD~1"
            )
        ui.ok(f"pushed {branch} and {tag} to {remote}")
    finally:
        if modified and not committed:
            ui.warn(f"restoring Cargo.toml, Cargo.lock and {CHANGELOG_FILE}")
            run_git(
                "reset",
                "-q",
                "--",
                "Cargo.toml",
                "Cargo.lock",
                CHANGELOG_FILE,
                check=False,
            )
            run_git("checkout", "--", "Cargo.toml", "Cargo.lock", check=False)
            # The changelog may not exist before the first release that
            # writes it, so restore its exact prior state instead.
            restore_changelog(changelog_path, changelog_before)

    ui.success_card(tag, repo_url)

    if args.watch:
        print()
        watch_release_workflow(tag, ui)

    return 0


def main(argv: Optional[Sequence[str]] = None) -> int:
    raw_argv = list(sys.argv[1:] if argv is None else argv)
    try:
        if raw_argv and raw_argv[0] == "changelog":
            return run_changelog(raw_argv[1:])
        if raw_argv and raw_argv[0] == "manifest":
            return run_manifest(raw_argv[1:])
        return run_release(raw_argv)
    except ReleaseError as err:
        c = Palette()
        print(f"{c.red}{c.bold}error:{c.reset} {err}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        c = Palette()
        print(f"\n{c.red}{c.bold}error:{c.reset} aborted", file=sys.stderr)
        return 130


if __name__ == "__main__":
    raise SystemExit(main())
