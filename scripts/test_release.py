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
from unittest import mock
import urllib.error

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
        self,
        subject: str,
        body: str = "",
        sha: str = "abcdef1234567",
        author_name: str = "",
        author_email: str = "",
    ) -> release.Commit:
        return release.parse_commit(
            sha,
            sha[:7],
            subject,
            body,
            author_name=author_name,
            author_email=author_email,
        )

    def test_parse_git_log_and_filter_release_commits(self) -> None:
        raw = (
            "1111111aaaa\x1f1111111\x1fJeremy JUNAC\x1fjeremy.junac@outlook.com\x1fchore: release v0.2.0\x1f\x1e"
            "2222222bbbb\x1f2222222\x1fsephizack\x1fbisegna.tony@gmail.com\x1ffeat(links): open local paths (#7)\x1f\x1e"
            "3333333cccc\x1f3333333\x1fAlice\x1falice@example.com\x1fmem: pack scrollback rows\x1f"
            "body line\n\nCo-authored-by: Bob <12345+bob@users.noreply.github.com>\n\x1e"
        )
        commits = release.parse_git_log(raw)
        self.assertEqual(len(commits), 3)
        self.assertTrue(commits[0].is_release_commit)
        self.assertEqual(commits[0].author_email, "jeremy.junac@outlook.com")
        self.assertEqual(commits[1].kind, "feat")
        self.assertEqual(commits[1].scope, "links")
        self.assertEqual(commits[1].author_name, "sephizack")
        self.assertEqual(commits[1].subject_pr_number, 7)
        self.assertEqual(commits[2].kind, "mem")
        self.assertEqual(
            commits[2].co_authors,
            (("Bob", "12345+bob@users.noreply.github.com"),),
        )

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

    def test_render_changelog_inline_external_credits_all_sections(self) -> None:
        commits = [
            self._commit("feat!: drop old config (#10)", sha="1111111aaaaaa"),
            self._commit(
                "feat(config): new schema (#11)",
                body="Details.\n\nBREAKING CHANGE: remove legacy key",
                sha="2222222bbbbbb",
            ),
            self._commit(
                "feat: add neovim theme",
                sha="3333333cccccc",
            ),
            self._commit("fix: maintainer fix (#12)", sha="4444444dddddd"),
            self._commit("revert: broken toggle (#13)", sha="5555555eeeeee"),
            self._commit("perf: faster loop", sha="6666666ffffff"),
            self._commit("docs(readme): clarify shortcuts", sha="7777777000000"),
            self._commit("plain misc change", sha="8888888111111"),
        ]
        credits = {
            "1111111aaaaaa": release.CommitCredit(("@alice",), pr_number=10),
            "2222222bbbbbb": release.CommitCredit(("@alice", "@bob"), pr_number=11),
            "3333333cccccc": release.CommitCredit(("@sephizack",), pr_number=2),
            "5555555eeeeee": release.CommitCredit(("@carol",), pr_number=13),
            "6666666ffffff": release.CommitCredit(("@dave",), pr_number=None),
            "7777777000000": release.CommitCredit(("Jane Doe",), pr_number=15),
            "8888888111111": release.CommitCredit(("Jane Doe",), pr_number=None),
        }
        md = release.render_changelog(
            commits,
            prev_tag="v0.3.4",
            target_ref="v0.3.5",
            repo_url="https://github.com/jjunac/cometty",
            credits=credits,
        )
        # Breaking `!` strips duplicate (#10) and omits SHA when PR # is known.
        self.assertIn("- drop old config (PR #10 by @alice)", md)
        self.assertNotIn("1111111", md)
        # Breaking footer + Features line both credit multiple contributors without SHA.
        self.assertIn("- **config:** remove legacy key (PR #11 by @alice, @bob)", md)
        self.assertIn("- **config:** new schema (PR #11 by @alice, @bob)", md)
        self.assertNotIn("2222222", md)
        # Normal external feat with PR # omits SHA.
        self.assertIn("- add neovim theme (PR #2 by @sephizack)", md)
        self.assertNotIn("3333333", md)
        # Maintainer bullet stays unchanged (keeps (#12) and SHA).
        self.assertIn("- maintainer fix (#12) (4444444)", md)
        # Revert strips trailing (#13) and credits contributor.
        self.assertIn("- Revert: broken toggle (PR #13 by @carol)", md)
        # External commit without PR # keeps SHA inside the single parenthetical.
        self.assertIn("- faster loop (6666666 by @dave)", md)
        # Maintenance section also credits external contributors.
        self.assertIn(
            "- **docs(readme):** clarify shortcuts (PR #15 by Jane Doe)", md
        )
        # Other Changes offline fallback without PR # uses plain display name.
        self.assertIn("- plain misc change (8888888 by Jane Doe)", md)


class ContributorAttributionTests(unittest.TestCase):
    def _commit(
        self,
        subject: str,
        *,
        sha: str,
        author_name: str,
        author_email: str,
        body: str = "",
    ) -> release.Commit:
        return release.parse_commit(
            sha,
            sha[:7],
            subject,
            body,
            author_name=author_name,
            author_email=author_email,
        )

    def test_identity_parsing_helpers(self) -> None:
        self.assertEqual(
            release.parse_github_repo("https://github.com/jjunac/cometty"),
            ("jjunac", "cometty"),
        )
        self.assertEqual(
            release.parse_github_repo("https://github.com/jjunac/cometty.git"),
            ("jjunac", "cometty"),
        )
        self.assertIsNone(release.parse_github_repo("https://gitlab.com/a/b"))
        self.assertIsNone(release.parse_github_repo(None))

        self.assertEqual(
            release.parse_github_noreply_login("22135212+jjunac@users.noreply.github.com"),
            "jjunac",
        )
        self.assertEqual(
            release.parse_github_noreply_login("octocat@users.noreply.github.com"),
            "octocat",
        )
        self.assertEqual(
            release.parse_github_noreply_login(
                "49699333+dependabot[bot]@users.noreply.github.com"
            ),
            "dependabot[bot]",
        )
        self.assertIsNone(release.parse_github_noreply_login("alice@example.com"))

        self.assertEqual(
            release.parse_merge_commit_subject(
                "Merge pull request #2 from sephizack/devtony"
            ),
            release.MergePrInfo(pr_number=2, fork_owner="sephizack"),
        )
        self.assertIsNone(
            release.parse_merge_commit_subject("Merge branch 'main' into feature")
        )

        self.assertEqual(
            release.extract_subject_pr_number("feat: add zoom (#12)"), 12
        )
        self.assertIsNone(release.extract_subject_pr_number("feat: add zoom"))
        self.assertEqual(
            release.strip_trailing_pr_number("add zoom (#12)", 12), "add zoom"
        )
        self.assertEqual(
            release.strip_trailing_pr_number("fix (#9)", 12), "fix (#9)"
        )
        self.assertEqual(
            release.strip_trailing_pr_number("(#12)", 12), "(#12)"
        )

        self.assertTrue(release.is_bot_identity("dependabot[bot]", "bot@example.com"))
        self.assertTrue(
            release.is_bot_identity("App", "a@b.com", login="renovate[bot]")
        )
        self.assertTrue(
            release.is_bot_identity("Bot", "a@b.com", author_type="Bot")
        )
        self.assertTrue(
            release.is_bot_identity("Claude", "noreply@anthropic.com")
        )
        self.assertTrue(
            release.is_bot_identity(
                "Copilot", "198982749+Copilot@users.noreply.github.com"
            )
        )
        self.assertFalse(
            release.is_bot_identity(
                "sephizack", "bisegna.tony@gmail.com", login="sephizack", author_type="User"
            )
        )

        logins, emails = release.parse_maintainer_specs(
            ["@Alice, bob@example.com", "carol"]
        )
        self.assertEqual(logins, {"alice", "carol"})
        self.assertEqual(emails, {"bob@example.com"})

    def test_resolve_commit_credits_maintainer_bots_coauthors_and_fallbacks(self) -> None:
        commits = [
            # Maintainer via inferred email (unpushed commit, no GitHub meta).
            self._commit(
                "ci: speed up build",
                sha="0000001aaaaaa",
                author_name="Jeremy JUNAC",
                author_email="jeremy.junac@outlook.com",
            ),
            # Maintainer via GitHub noreply email.
            self._commit(
                "fix: small tweak",
                sha="0000002bbbbbb",
                author_name="Jeremy Junac",
                author_email="22135212+jjunac@users.noreply.github.com",
            ),
            # Maintainer via new email learned from GitHub API on another commit.
            self._commit(
                "fix: unpushed with alt email",
                sha="0000003cccccc",
                author_name="Jeremy",
                author_email="jeremy.alt@example.com",
            ),
            # External via GitHub API + merge PR.
            self._commit(
                "feat: add neovim theme",
                sha="1111111aaaaaa",
                author_name="Tony Bisegna",
                author_email="bisegna.tony@gmail.com",
            ),
            # External offline via single-author fork merge PR.
            self._commit(
                "feat: offline fork contribution",
                sha="2222222bbbbbb",
                author_name="Tony Bisegna",
                author_email="tony.offline@example.com",
            ),
            # Multi-author fork PR offline: do NOT blindly assign fork_owner to non-matching author.
            self._commit(
                "feat: org fork commit A",
                sha="3333333cccccc",
                author_name="Jane Doe",
                author_email="jane@example.com",
            ),
            self._commit(
                "feat: org fork commit B",
                sha="3333334dddddd",
                author_name="John Roe",
                author_email="john@example.com",
            ),
            # Same-repo PR (fork owner is maintainer): do NOT assign @jjunac to external author.
            self._commit(
                "fix: commit on main-repo branch",
                sha="4444444eeeeee",
                author_name="External Person",
                author_email="ext@example.com",
            ),
            # Squash-merged external with noreply email + human & AI co-authors + duplicate co-author.
            self._commit(
                "feat: squash feature (#20)",
                sha="5555555ffffff",
                author_name="Alice",
                author_email="101+alice@users.noreply.github.com",
                body=(
                    "Details.\n\n"
                    "Co-authored-by: Alice <101+alice@users.noreply.github.com>\n"
                    "Co-authored-by: Bob <202+bob@users.noreply.github.com>\n"
                    "Co-authored-by: Jeremy <jeremy.junac@outlook.com>\n"
                    "Co-authored-by: Claude <noreply@anthropic.com>\n"
                ),
            ),
            # Maintainer primary author + external co-author -> credits only external co-author.
            self._commit(
                "fix: pair fix (#21)",
                sha="6666666000000",
                author_name="Jeremy JUNAC",
                author_email="jeremy.junac@outlook.com",
                body="Co-authored-by: Carol <303+carol@users.noreply.github.com>\n",
            ),
            # Rebase-merged external with PR resolved via GitHub API.
            self._commit(
                "perf: rebased optimization",
                sha="7777777111111",
                author_name="Dave",
                author_email="dave@example.com",
            ),
            # Bot commit (must not be credited).
            self._commit(
                "build(deps): bump ureq (#22)",
                sha="8888888222222",
                author_name="dependabot[bot]",
                author_email="49699333+dependabot[bot]@users.noreply.github.com",
            ),
            # Explicit extra maintainer excluded (online via GitHub login).
            self._commit(
                "fix: co-maintainer fix",
                sha="9999999333333",
                author_name="CoMaint",
                author_email="comaint@example.com",
            ),
            # Explicit extra maintainer excluded offline when fork_owner matches author_name.
            self._commit(
                "fix: offline co-maintainer PR",
                sha="9999999444444",
                author_name="CoMaint",
                author_email="comaint.offline@example.com",
            ),
        ]

        merge_prs = {
            "1111111aaaaaa": release.MergePrInfo(pr_number=2, fork_owner="sephizack"),
            "2222222bbbbbb": release.MergePrInfo(pr_number=3, fork_owner="offlineuser"),
            "3333333cccccc": release.MergePrInfo(pr_number=4, fork_owner="some-org"),
            "3333334dddddd": release.MergePrInfo(pr_number=4, fork_owner="some-org"),
            "4444444eeeeee": release.MergePrInfo(pr_number=5, fork_owner="jjunac"),
            "9999999444444": release.MergePrInfo(pr_number=6, fork_owner="comaint"),
        }
        github_commits = {
            # Unrelated pushed commit teaching maintainer's alt email.
            "aaaaaaa999999": release.GitHubCommitMeta(
                login="jjunac", is_bot=False, author_email="jeremy.alt@example.com"
            ),
            "1111111aaaaaa": release.GitHubCommitMeta(
                login="sephizack", is_bot=False, author_email="bisegna.tony@gmail.com"
            ),
            "7777777111111": release.GitHubCommitMeta(
                login="davegh", is_bot=False, author_email="dave@example.com", pr_number=25
            ),
            "8888888222222": release.GitHubCommitMeta(
                login="dependabot[bot]",
                is_bot=True,
                author_email="49699333+dependabot[bot]@users.noreply.github.com",
            ),
            "9999999333333": release.GitHubCommitMeta(
                login="comaint", is_bot=False, author_email="comaint@example.com"
            ),
        }

        credits = release.resolve_commit_credits(
            commits,
            maintainer_logins={"jjunac", "comaint"},
            maintainer_emails={"jeremy.junac@outlook.com"},
            merge_prs=merge_prs,
            github_commits=github_commits,
        )

        self.assertNotIn("0000001aaaaaa", credits)
        self.assertNotIn("0000002bbbbbb", credits)
        self.assertNotIn("0000003cccccc", credits)
        self.assertNotIn("8888888222222", credits)
        self.assertNotIn("9999999333333", credits)
        self.assertNotIn("9999999444444", credits)

        self.assertEqual(
            credits["1111111aaaaaa"],
            release.CommitCredit(("@sephizack",), pr_number=2),
        )
        self.assertEqual(
            credits["2222222bbbbbb"],
            release.CommitCredit(("@offlineuser",), pr_number=3),
        )
        self.assertEqual(
            credits["3333333cccccc"],
            release.CommitCredit(("Jane Doe",), pr_number=4),
        )
        self.assertEqual(
            credits["3333334dddddd"],
            release.CommitCredit(("John Roe",), pr_number=4),
        )
        self.assertEqual(
            credits["4444444eeeeee"],
            release.CommitCredit(("External Person",), pr_number=5),
        )
        self.assertEqual(
            credits["5555555ffffff"],
            release.CommitCredit(("@alice", "@bob"), pr_number=20),
        )
        self.assertEqual(
            credits["6666666000000"],
            release.CommitCredit(("@carol",), pr_number=21),
        )
        self.assertEqual(
            credits["7777777111111"],
            release.CommitCredit(("@davegh",), pr_number=25),
        )

    def test_fetch_github_commits_uses_compare_and_bounded_pr_lookups(self) -> None:
        commits = [
            # Merge PR commit: already has PR #2 from merge_prs -> must NOT query /pulls.
            self._commit(
                "feat: merged pr",
                sha="aaa1111",
                author_name="sephizack",
                author_email="bisegna.tony@gmail.com",
            ),
            # Rebase-merged external commit: lacks PR # -> SHOULD query /pulls.
            self._commit(
                "fix: rebased pr",
                sha="bbb2222",
                author_name="Alice",
                author_email="alice@example.com",
            ),
            # Maintainer commit: must NOT query /pulls.
            self._commit(
                "fix: owner fix",
                sha="ccc3333",
                author_name="Jeremy JUNAC",
                author_email="jeremy.junac@outlook.com",
            ),
            # Unpushed local external commit (not in compare response): must NOT query /pulls.
            self._commit(
                "fix: local only",
                sha="ddd4444",
                author_name="Local",
                author_email="local@example.com",
            ),
        ]
        calls: list[str] = []

        def fake_api_get(endpoint: str) -> object:
            calls.append(endpoint)
            if endpoint == "repos/jjunac/cometty/compare/base000...head999":
                return {
                    "commits": [
                        {
                            "sha": "aaa1111",
                            "author": {"login": "sephizack", "type": "User"},
                            "commit": {
                                "author": {
                                    "name": "sephizack",
                                    "email": "bisegna.tony@gmail.com",
                                }
                            },
                        },
                        {
                            "sha": "bbb2222",
                            "author": {"login": "alicegh", "type": "User"},
                            "commit": {
                                "author": {
                                    "name": "Alice",
                                    "email": "alice@example.com",
                                }
                            },
                        },
                        {
                            "sha": "ccc3333",
                            "author": {"login": "jjunac", "type": "User"},
                            "commit": {
                                "author": {
                                    "name": "Jeremy JUNAC",
                                    "email": "jeremy.junac@outlook.com",
                                }
                            },
                        },
                    ]
                }
            if endpoint == "repos/jjunac/cometty/commits/bbb2222/pulls":
                return [
                    {
                        "number": 99,
                        "merged_at": None,
                        "base": {"repo": {"full_name": "jjunac/cometty"}},
                    },
                    {
                        "number": 42,
                        "merged_at": "2026-12-01T00:00:00Z",
                        "base": {"repo": {"full_name": "jjunac/cometty"}},
                    },
                    {
                        "number": 1,
                        "merged_at": "2026-12-01T00:00:00Z",
                        "base": {"repo": {"full_name": "someone/fork"}},
                    },
                ]
            raise AssertionError(f"unexpected endpoint: {endpoint}")

        meta = release.fetch_github_commits(
            commits,
            repo_url="https://github.com/jjunac/cometty",
            base_sha="base000",
            remote_head_sha="head999",
            maintainer_logins={"jjunac"},
            maintainer_emails=set(),
            merge_prs={"aaa1111": release.MergePrInfo(pr_number=2, fork_owner="sephizack")},
            api_get=fake_api_get,
        )

        self.assertEqual(
            calls,
            [
                "repos/jjunac/cometty/compare/base000...head999",
                "repos/jjunac/cometty/commits/bbb2222/pulls",
            ],
        )
        self.assertEqual(meta["aaa1111"].login, "sephizack")
        self.assertIsNone(meta["aaa1111"].pr_number)
        self.assertEqual(meta["bbb2222"].login, "alicegh")
        self.assertEqual(meta["bbb2222"].pr_number, 42)
        self.assertEqual(meta["ccc3333"].login, "jjunac")
        self.assertNotIn("ddd4444", meta)

        # Non-GitHub repo URL makes zero API calls.
        non_gh_calls: list[str] = []
        self.assertEqual(
            release.fetch_github_commits(
                commits,
                repo_url="https://gitlab.com/jjunac/cometty",
                base_sha="base000",
                remote_head_sha="head999",
                maintainer_logins={"jjunac"},
                maintainer_emails=set(),
                merge_prs={},
                api_get=lambda ep: non_gh_calls.append(ep) or None,
            ),
            {},
        )
        self.assertEqual(non_gh_calls, [])

        # Graceful fallback when API returns None (e.g. network failure / rate limit).
        self.assertEqual(
            release.fetch_github_commits(
                commits,
                repo_url="https://github.com/jjunac/cometty",
                base_sha="base000",
                remote_head_sha="head999",
                maintainer_logins={"jjunac"},
                maintainer_emails=set(),
                merge_prs={},
                api_get=lambda _ep: None,
            ),
            {},
        )

    def test_github_client_circuit_breaker_and_gh_fallback(self) -> None:
        # 404 keeps client enabled; 403 rate limit trips circuit breaker.
        client = release.GitHubClient(token="tok", use_gh=False)
        responses = [
            urllib.error.HTTPError("https://api.github.com/a", 404, "Not Found", {}, None),
            urllib.error.HTTPError("https://api.github.com/b", 403, "Forbidden", {}, None),
        ]
        seen_urls: list[str] = []

        def fake_urlopen(req, timeout=None):  # type: ignore[no-untyped-def]
            seen_urls.append(req.full_url)
            raise responses.pop(0)

        with mock.patch.object(release.urllib.request, "urlopen", side_effect=fake_urlopen):
            self.assertIsNone(client.get_json("repos/a/b/compare/1...2"))
            self.assertFalse(client.disabled)
            self.assertIsNone(client.get_json("repos/a/b/compare/1...3"))
            self.assertTrue(client.disabled)
            self.assertEqual(client.last_error, "HTTP 403")
            # Subsequent calls short-circuit without touching urlopen again.
            self.assertIsNone(client.get_json("repos/a/b/compare/1...4"))
        self.assertEqual(len(seen_urls), 2)

        # Unauthenticated `gh api` falls back once to urllib and stops invoking gh.
        gh_client = release.GitHubClient(token="", use_gh=True)
        gh_calls = 0

        def fake_run(*_args, **_kwargs):  # type: ignore[no-untyped-def]
            nonlocal gh_calls
            gh_calls += 1
            return subprocess.CompletedProcess(
                args=["gh"],
                returncode=1,
                stdout="",
                stderr="To get started with GitHub CLI, please run:  gh auth login",
            )

        class FakeResp:
            def __enter__(self) -> "FakeResp":
                return self

            def __exit__(self, *_exc: object) -> None:
                return None

            def read(self) -> bytes:
                return b'{"ok": true}'

        with (
            mock.patch.object(release.subprocess, "run", side_effect=fake_run),
            mock.patch.object(release.urllib.request, "urlopen", return_value=FakeResp()),
        ):
            self.assertEqual(gh_client.get_json("repos/a/b/commits"), {"ok": True})
            self.assertEqual(gh_client.get_json("repos/a/b/commits"), {"ok": True})
        self.assertEqual(gh_calls, 1)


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

    def test_offline_external_contributor_credits_in_real_git_repo(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)

            def git(
                *args: str,
                author_name: str = "Owner Name",
                author_email: str = "owner@example.com",
            ) -> str:
                env = {
                    **dict(release.os.environ),
                    "GIT_AUTHOR_NAME": author_name,
                    "GIT_AUTHOR_EMAIL": author_email,
                    "GIT_COMMITTER_NAME": author_name,
                    "GIT_COMMITTER_EMAIL": author_email,
                }
                return subprocess.run(
                    ["git", *args],
                    cwd=str(repo),
                    env=env,
                    text=True,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    check=True,
                ).stdout

            git("init", "-q", "-b", "main")
            (repo / "app.txt").write_text("v1\n", encoding="utf-8")
            git("add", "app.txt")
            git("commit", "-q", "-m", "feat: initial")
            git("commit", "-q", "--allow-empty", "-m", "chore: release v0.1.0")
            git("tag", "-a", "v0.1.0", "-m", "cometty v0.1.0")

            # External fork PR merged with a GitHub-style merge commit.
            git("checkout", "-q", "-b", "contrib-branch")
            (repo / "theme.txt").write_text("neovim\n", encoding="utf-8")
            git("add", "theme.txt")
            git(
                "commit",
                "-q",
                "-m",
                "feat: add neovim theme",
                author_name="Tony Bisegna",
                author_email="tony@external.dev",
            )
            (repo / "docs.txt").write_text("doc\n", encoding="utf-8")
            git("add", "docs.txt")
            git(
                "commit",
                "-q",
                "-m",
                "docs: document theme",
                author_name="Tony Bisegna",
                author_email="tony@external.dev",
            )
            git("checkout", "-q", "main")
            git(
                "merge",
                "-q",
                "--no-ff",
                "contrib-branch",
                "-m",
                "Merge pull request #7 from sephizack/devtony",
                author_name="Owner Name",
                author_email="12345+ownerlogin@users.noreply.github.com",
            )

            # Squash-merged external PR with GitHub noreply email.
            (repo / "fix.txt").write_text("fix\n", encoding="utf-8")
            git("add", "fix.txt")
            git(
                "commit",
                "-q",
                "-m",
                "fix: handle edge case (#8)",
                author_name="Alice",
                author_email="999+alice@users.noreply.github.com",
            )

            # Maintainer local commit after the PRs.
            (repo / "ci.txt").write_text("ci\n", encoding="utf-8")
            git("add", "ci.txt")
            git("commit", "-q", "-m", "ci: streamline workflow")
            ci_sha = git("rev-parse", "--short", "HEAD").strip()

            orig_root = release.ROOT
            try:
                release.ROOT = repo
                commits = release.collect_commits("v0.1.0", "HEAD")
                credits = release.collect_commit_credits(
                    commits,
                    prev_tag="v0.1.0",
                    to_ref="HEAD",
                    remote="origin",
                    repo_url="https://github.com/ownerlogin/cometty",
                    use_github=False,
                )
                md = release.render_changelog(
                    commits,
                    prev_tag="v0.1.0",
                    target_ref="v0.2.0",
                    repo_url="https://github.com/ownerlogin/cometty",
                    credits=credits,
                )
                self.assertIn("- add neovim theme (PR #7 by @sephizack)", md)
                self.assertIn("- **docs:** document theme (PR #7 by @sephizack)", md)
                self.assertIn("- handle edge case (PR #8 by @alice)", md)
                self.assertNotIn("(#8)", md)
                self.assertIn(f"- **ci:** streamline workflow ({ci_sha})", md)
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

    def test_ansi_renderer_styles_mentions_prs_and_credit_shas_safely(self) -> None:
        md = (
            "- add themes (PR #2 by @sephizack)\n"
            "- fallback change (7bce53c by @alice, @bob)\n"
            "- email user@example.com with `@code` and `#99` (dbf40cd)\n"
        )
        color_lines = release.render_markdown_ansi(
            md, release.Palette(enabled=True), width=80
        )
        joined = "\n".join(color_lines)
        plain = release.ANSI_ESCAPE_RE.sub("", joined)

        self.assertIn("• add themes (PR #2 by @sephizack)", plain)
        self.assertIn("• fallback change (7bce53c by @alice, @bob)", plain)
        self.assertIn("• email user@example.com with @code and #99 (dbf40cd)", plain)

        # PR #2 in blue, @mentions in magenta, fallback SHA dimmed.
        self.assertIn("\033[34m#2\033[39m", joined)
        self.assertIn("\033[35m@sephizack\033[39m", joined)
        self.assertIn("\033[2m7bce53c\033[22m", joined)
        self.assertIn("\033[35m@alice\033[39m", joined)
        self.assertIn("\033[35m@bob\033[39m", joined)
        # Email is NOT treated as @mention; backtick spans keep cyan code styling.
        self.assertIn("user@example.com", joined)
        self.assertNotIn("\033[35m@example", joined)
        self.assertIn("\033[36m@code\033[39m", joined)
        self.assertIn("\033[36m#99\033[39m", joined)

        # Plain palette emits no ANSI escapes and preserves text verbatim.
        plain_lines = release.render_markdown_ansi(
            md, release.Palette(enabled=False), width=80
        )
        plain_joined = "\n".join(plain_lines)
        self.assertNotIn("\033[", plain_joined)
        self.assertIn("• add themes (PR #2 by @sephizack)", plain_joined)
        self.assertIn("• fallback change (7bce53c by @alice, @bob)", plain_joined)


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


class ChangelogFileTests(unittest.TestCase):
    """`CHANGELOG.md` maintenance: the entry format the app parses."""

    NOTES = "### Features\n\n- add thing (abc1234)\n"

    def test_first_entry_creates_the_header_and_a_dated_section(self) -> None:
        text = release.prepend_changelog(None, "0.4.0", "2026-12-02", self.NOTES)
        self.assertTrue(text.startswith("# Changelog\n"))
        self.assertIn("\n## 0.4.0 - 2026-12-02\n\n### Features\n", text)
        self.assertEqual(release.changelog_versions(text), ["0.4.0"])
        self.assertTrue(text.endswith("- add thing (abc1234)\n"))

    def test_new_entries_go_above_older_ones_and_keep_the_header(self) -> None:
        text = release.prepend_changelog(None, "0.4.0", "2026-12-02", self.NOTES)
        text = release.prepend_changelog(text, "0.4.1", "2026-12-03", "- fix\n")
        text = release.prepend_changelog(text, "0.5.0", "2026-12-04", "- feat\n")
        self.assertEqual(
            release.changelog_versions(text), ["0.5.0", "0.4.1", "0.4.0"]
        )
        self.assertEqual(text.count("# Changelog"), 1)
        # Older entries are untouched.
        self.assertIn("## 0.4.0 - 2026-12-02\n\n### Features", text)

    def test_a_duplicate_version_is_rejected(self) -> None:
        text = release.prepend_changelog(None, "0.4.0", "2026-12-02", self.NOTES)
        with self.assertRaises(release.ReleaseError):
            release.prepend_changelog(text, "0.4.0", "2026-12-03", self.NOTES)

    def test_bad_version_or_date_is_rejected(self) -> None:
        for version, date in (("v0.4.0", "2026-12-02"), ("0.4.0", "12/02/2026")):
            with self.assertRaises(release.ReleaseError):
                release.format_changelog_entry(version, date, self.NOTES)

    def test_note_headings_do_not_look_like_entries(self) -> None:
        notes = "## Not a version\n\n### Features\n\n- x\n"
        text = release.prepend_changelog(None, "0.4.0", "2026-12-02", notes)
        self.assertEqual(release.changelog_versions(text), ["0.4.0"])

    def test_full_changelog_sorts_numerically_newest_first(self) -> None:
        text = release.render_full_changelog(
            [
                ("0.3.9", "2026-11-01", "- a\n"),
                ("0.3.10", "2026-12-01", "- b\n"),
                ("0.2.0", "2026-10-01", "- c\n"),
            ]
        )
        self.assertEqual(
            release.changelog_versions(text), ["0.3.10", "0.3.9", "0.2.0"]
        )

    def test_restore_removes_a_new_file_and_rewrites_an_existing_one(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "CHANGELOG.md"
            path.write_text("new\n", encoding="utf-8")
            release.restore_changelog(path, None)
            self.assertFalse(path.exists())
            path.write_text("changed\n", encoding="utf-8")
            release.restore_changelog(path, "before\n")
            self.assertEqual(path.read_text(encoding="utf-8"), "before\n")

    def test_all_tags_uses_annotated_notes_and_generates_for_lightweight(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            env = {
                "GIT_AUTHOR_NAME": "Test",
                "GIT_AUTHOR_EMAIL": "test@example.com",
                "GIT_COMMITTER_NAME": "Test",
                "GIT_COMMITTER_EMAIL": "test@example.com",
            }

            def git(*args: str) -> None:
                subprocess.run(
                    ["git", *args],
                    cwd=str(repo),
                    env={**dict(release.os.environ), **env},
                    check=True,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                )

            git("init", "-q")
            (repo / "a.txt").write_text("1\n", encoding="utf-8")
            git("add", "a.txt")
            git("commit", "-q", "-m", "feat: first thing")
            git("tag", "v0.1.0")  # lightweight: notes are generated
            (repo / "a.txt").write_text("2\n", encoding="utf-8")
            git("add", "a.txt")
            git("commit", "-q", "-m", "fix: second thing")
            msg_file = repo / "msg.txt"
            msg_file.write_text(
                release.format_tag_message("v0.1.1", "### Bug Fixes\n\n- custom\n"),
                encoding="utf-8",
            )
            git("tag", "-a", "--cleanup=verbatim", "v0.1.1", "-F", str(msg_file))
            msg_file.unlink()
            git("tag", "not-a-release")

            orig_root = release.ROOT
            try:
                release.ROOT = repo
                text = release.build_all_tags_changelog(None)
            finally:
                release.ROOT = orig_root

        self.assertEqual(release.changelog_versions(text), ["0.1.1", "0.1.0"])
        self.assertIn("- custom", text)
        self.assertIn("first thing", text)
        self.assertNotIn("not-a-release", text)


if __name__ == "__main__":
    unittest.main()
