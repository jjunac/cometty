#!/usr/bin/env python3
"""Offline unit tests for scripts/capture_demo.py and demo scenes (stdlib only)."""
from __future__ import annotations

from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parent
ROOT = SCRIPTS.parent
sys.path.insert(0, str(SCRIPTS))
import capture_demo  # noqa: E402

SESSION_SH = SCRIPTS / "demo" / "session.sh"
SCRIPT = SCRIPTS / "capture_demo.py"
ANSI = re.compile(r"\x1b\][^\x07]*\x07|\x1b\[[0-9;?]*[A-Za-z]")


def render_scene(state: Path) -> tuple[str, list[str]]:
    res = subprocess.run(
        ["/bin/sh", str(SESSION_SH), str(state), "--once"],
        capture_output=True,
        text=True,
        check=True,
    )
    visible = ANSI.sub("", res.stdout)
    return res.stdout, visible.splitlines()


class HelperTests(unittest.TestCase):
    def test_help_lists_options(self) -> None:
        res = subprocess.run(
            [sys.executable, "-B", str(SCRIPT), "--help"],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(res.returncode, 0, res.stderr)
        for option in ("--out", "--no-build", "--keep-raw"):
            self.assertIn(option, res.stdout)

    def test_shell_arg_quotes_for_split_shell_command(self) -> None:
        self.assertEqual(capture_demo.shell_arg("/bin/sh"), "/bin/sh")
        self.assertEqual(capture_demo.shell_arg("/tmp/demo dir"), "'/tmp/demo dir'")
        self.assertEqual(capture_demo.shell_arg("/tmp/it's"), '"/tmp/it\'s"')
        self.assertEqual(
            capture_demo.shell_arg('/tmp/a"b\\c'),
            '\'/tmp/a"b\\c\'',
        )
        self.assertEqual(
            capture_demo.shell_arg('/tmp/a\'b"c\\d'),
            '"/tmp/a\'b\\"c\\\\d"',
        )
        with self.assertRaises(capture_demo.DemoError):
            capture_demo.shell_arg("bad\npath")

    def test_render_config_is_isolated_and_deterministic(self) -> None:
        cfg = capture_demo.render_config(
            theme="tokyo-night",
            font_size=15.0,
            width=960,
            height=640,
            shell_command="/bin/sh '/repo/scripts/demo/session.sh' '/tmp/state'",
            cwd="/tmp/home/cometty",
        )
        self.assertEqual(
            cfg,
            capture_demo.render_config(
                theme="tokyo-night",
                font_size=15.0,
                width=960,
                height=640,
                shell_command="/bin/sh '/repo/scripts/demo/session.sh' '/tmp/state'",
                cwd="/tmp/home/cometty",
            ),
        )
        self.assertIn('[theme]\nname = "tokyo-night"', cfg)
        self.assertIn("width = 960\nheight = 640", cfg)
        self.assertIn('confirm_close = "never"', cfg)
        self.assertIn("[session]\nrestore = \"off\"", cfg)
        self.assertIn('[tabbar]\n# The demo script sets a deliberate OSC 2 title per scene; show it verbatim.\ntitle_format = "$title"\nhover_tooltip = false', cfg)
        self.assertIn("[log]\nfilter = \"off\"", cfg)
        self.assertIn("[update]\nenabled = false", cfg)
        self.assertIn(
            'shell = "/bin/sh \'/repo/scripts/demo/session.sh\' \'/tmp/state\'"',
            cfg,
        )
        self.assertIn('cwd = "/tmp/home/cometty"', cfg)

    def test_place_origin_centers_and_validates_display(self) -> None:
        self.assertEqual(capture_demo.place_origin([1680.0, 1050.0]), (360, 205))
        self.assertEqual(capture_demo.place_origin([1280.0, 800.0]), (160, 80))
        self.assertEqual(capture_demo.place_origin([1000.0, 700.0]), (20, 30))
        with self.assertRaises(capture_demo.DemoError):
            capture_demo.place_origin([999.0, 700.0])
        with self.assertRaises(capture_demo.DemoError):
            capture_demo.place_origin([1000.0, 699.0])

    def test_parse_window_rect(self) -> None:
        result = {"window": {"bounds": [80.0, 60.0, 960.0, 640.0]}}
        self.assertEqual(capture_demo.parse_window_rect(result), (80, 60, 960, 640))
        with self.assertRaises(capture_demo.DemoError):
            capture_demo.parse_window_rect({})
        with self.assertRaises(capture_demo.DemoError):
            capture_demo.parse_window_rect({"window": {"bounds": [0, 0, 100, 100]}})

    def test_trim_end_seconds(self) -> None:
        self.assertEqual(capture_demo.trim_end_seconds(9.5), 9.8)
        self.assertEqual(capture_demo.trim_end_seconds(0.1), 1.0)
        self.assertEqual(
            capture_demo.trim_end_seconds(100.0),
            float(capture_demo.RECORD_SECONDS),
        )

    def test_screencapture_args_region_and_duration(self) -> None:
        args = capture_demo.screencapture_args(
            Path("/tmp/raw.mov"), (80, 60, 960, 640), 18
        )
        self.assertEqual(
            args,
            [
                "screencapture",
                "-x",
                "-v",
                "-V",
                "18",
                "-R",
                "80,60,960,640",
                "/tmp/raw.mov",
            ],
        )

    def test_ffmpeg_args_palette_scale_and_trim(self) -> None:
        raw, out = Path("/tmp/raw.mov"), Path("/tmp/demo.gif")
        args = capture_demo.ffmpeg_args(raw, out, 10.25)
        self.assertEqual(args[0], "ffmpeg")
        self.assertEqual(args[args.index("-i") + 1], str(raw))
        self.assertEqual(args[args.index("-t") + 1], "10.25")
        vf = args[args.index("-vf") + 1]
        self.assertIn("fps=12", vf)
        self.assertIn("scale=1100:-2:flags=lanczos", vf)
        self.assertIn("palettegen=stats_mode=diff", vf)
        self.assertIn(
            "paletteuse=dither=bayer:bayer_scale=3:diff_mode=rectangle", vf
        )
        self.assertIn("-an", args)
        self.assertEqual(args[args.index("-loop") + 1], "0")
        self.assertEqual(args[-1], str(out))

    def test_applescript_helpers_target_pid(self) -> None:
        script = capture_demo.key_script(4321, "d")
        self.assertIn("first process whose unix id is 4321", script)
        self.assertIn('keystroke "d" using command down', script)
        escape = capture_demo.key_code_script(4321, 53)
        self.assertIn("key code 53", escape)
        typed = capture_demo.type_text_script(4321, 'com"etty', 0.09)
        self.assertEqual(typed.count("keystroke "), 8)
        self.assertEqual(typed.count("delay 0.09"), 7)
        self.assertIn('keystroke "\\""', typed)


class SessionSceneTests(unittest.TestCase):
    def test_shell_syntax(self) -> None:
        res = subprocess.run(
            ["sh", "-n", str(SESSION_SH)],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(res.returncode, 0, res.stderr)

    def test_scenes_are_deterministic_fit_layout_and_mark_prompts(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            state = Path(tmp)
            raw1, lines1 = render_scene(state)
            raw2, lines2 = render_scene(state)
            raw3, lines3 = render_scene(state)
            self.assertEqual((state / "counter").read_text().strip(), "4")

            # The split-pane scenes must fit each pane (~52 columns at 960pt/15pt).
            self.assertLessEqual(max(len(line) for line in lines1), 44)
            self.assertLessEqual(max(len(line) for line in lines2), 44)
            self.assertLessEqual(max(len(line) for line in lines3), 70)
            for lines in (lines1, lines2, lines3):
                self.assertLessEqual(len(lines), 28)

            self.assertIn("cargo test --workspace", "\n".join(lines1))
            self.assertIn("build progress", "\n".join(lines2))
            self.assertIn("cometty · tokyo-night", "\n".join(lines3))
            self.assertGreaterEqual("\n".join(lines3).lower().count("cometty"), 5)

            self.assertIn("\x1b]2;cargo test | ~/cometty\x07", raw1)
            self.assertIn("\x1b]133;A\x07", raw1)
            self.assertIn("\x1b]133;C\x07", raw1)
            self.assertIn("\x1b]133;D;0\x07", raw1)
            self.assertIn("\x1b]2;cargo build | ~/cometty\x07", raw2)
            self.assertIn("\x1b]2;theme demo | ~/cometty\x07", raw3)
            for slot in (1, 2, 3):
                self.assertTrue((state / f"ready.{slot}").is_file())

        with tempfile.TemporaryDirectory() as tmp:
            raw1_again, _ = render_scene(Path(tmp))
            self.assertEqual(raw1, raw1_again)


if __name__ == "__main__":
    unittest.main()
