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

    @unittest.skipUnless(sys.platform == "darwin", "macOS-only bundle checks")
    def test_universal_build_invokes_cargo_once_with_both_targets(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            bin_dir = Path(tmp) / "bin"
            bin_dir.mkdir()
            log_file = Path(tmp) / "cargo.log"

            rustup = bin_dir / "rustup"
            rustup.write_text(
                "#!/bin/sh\n"
                "printf 'aarch64-apple-darwin\\nx86_64-apple-darwin\\n'\n",
                encoding="utf-8",
            )
            rustup.chmod(0o755)

            cargo = bin_dir / "cargo"
            cargo.write_text(
                "#!/bin/sh\n"
                'printf "%s\\n" "$*" >> "$CARGO_LOG_FILE"\n'
                "exit 42\n",
                encoding="utf-8",
            )
            cargo.chmod(0o755)

            env = {
                "PATH": f"{bin_dir}:/usr/bin:/bin",
                "CARGO_TARGET_DIR": str(Path(tmp) / "target"),
                "CARGO_LOG_FILE": str(log_file),
                "BUNDLE_VERSION": "1",
            }
            res = subprocess.run(
                ["bash", str(BUNDLE_SH), "--arch", "universal"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res.returncode, 42, res.stderr)
            calls = log_file.read_text(encoding="utf-8").splitlines()
            self.assertEqual(
                calls,
                [
                    "build --release --locked "
                    "--target aarch64-apple-darwin "
                    "--target x86_64-apple-darwin"
                ],
            )


if __name__ == "__main__":
    unittest.main()
