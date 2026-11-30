#!/usr/bin/env python3
"""Offline unit tests for scripts/bundle-macos.sh (stdlib only, headless-safe)."""
from __future__ import annotations

from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parent.parent
BUNDLE_SH = ROOT / "scripts" / "bundle-macos.sh"


class BundleScriptTests(unittest.TestCase):
    def test_shell_syntax(self) -> None:
        res = subprocess.run(
            ["bash", "-n", str(BUNDLE_SH)],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(res.returncode, 0, res.stderr)

    def test_help_documents_no_build(self) -> None:
        res = subprocess.run(
            ["bash", str(BUNDLE_SH), "--help"],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn("--no-build", res.stdout)

    @unittest.skipUnless(sys.platform == "darwin", "macOS-only bundle checks")
    def test_no_build_does_not_require_cargo_and_checks_prebuilt_binary(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            env = {
                "PATH": "/usr/bin:/bin",
                "CARGO_TARGET_DIR": tmp,
                "BUNDLE_VERSION": "1",
            }
            res = subprocess.run(
                ["bash", str(BUNDLE_SH), "--arch", "arm64", "--no-build"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("missing prebuilt binary:", res.stderr)
        self.assertIn("aarch64-apple-darwin/release/cometty", res.stderr)

    @unittest.skipUnless(sys.platform == "darwin", "macOS-only bundle checks")
    def test_no_build_universal_requires_both_architectures(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            arm64_bin = Path(tmp) / "aarch64-apple-darwin" / "release" / "cometty"
            arm64_bin.parent.mkdir(parents=True)
            arm64_bin.write_bytes(b"stub")
            env = {
                "PATH": "/usr/bin:/bin",
                "CARGO_TARGET_DIR": tmp,
                "BUNDLE_VERSION": "1",
            }
            res = subprocess.run(
                ["bash", str(BUNDLE_SH), "--no-build"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("missing prebuilt binary:", res.stderr)
        self.assertIn("x86_64-apple-darwin/release/cometty", res.stderr)


if __name__ == "__main__":
    unittest.main()
