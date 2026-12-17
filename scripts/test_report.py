#!/usr/bin/env python3
"""Unit tests for scripts/compare/report.py chart output (stdlib only, headless-safe)."""
from __future__ import annotations

from pathlib import Path
import io
import json
import sys
import tempfile
import unittest
from contextlib import redirect_stdout

sys.path.insert(0, str(Path(__file__).resolve().parent / "compare"))
import report  # noqa: E402


def records(term, startup, cpu, mib_s, fresh, latency_ms):
    sample = {"ok": True, "bytes": 2**20, "mib_s": mib_s, "terminal": {"cpu_ns": 10**8}}
    lat = {"misses": 0, "samples": [{"ms": v, "input_ms": 1.0} for v in latency_ms]}
    data = {
        "startup": {"cycles": [{"window_s": s, "agent_s": s} for s in startup]},
        "idle": {"cpu_pct": cpu, "wakeups_s": 1.0, "energy_mj_s": 0.1},
        "throughput": {"workloads": {"ascii": {"samples": [sample]}}},
        "memory": {"points": [
            {"label": "fresh", "footprint": fresh * 2**20, "peak": fresh * 2**20},
            {"label": "tabs_2_sgr", "footprint": 2 * fresh * 2**20, "peak": 3 * fresh * 2**20},
        ]},
        "latency": {"idle": lat, "loaded": lat},
    }
    return [{"terminal": term, "run": 0, "suite": k, "ok": True, "data": v} for k, v in data.items()]


class GuideChartTests(unittest.TestCase):
    def render(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        out = Path(tmp.name)
        (out / "raw").mkdir()
        for term, recs in (
            ("cometty", records("cometty", [0.4, 0.5], 0.02, 40.0, 60, [10, 20, 30])),
            ("kitty", records("kitty", [0.5, 0.5], 0.14, 150.0, 140, [12, 14])),
        ):
            if term == "cometty":
                recs[0]["data"]["tty"] = {"cols": 90, "rows": 40}
                recs[1]["data"]["tty"] = {"cols": 92, "rows": 41}
            (out / "raw" / f"{term}.jsonl").write_text("".join(json.dumps(r) + "\n" for r in recs))
        (out / "meta.json").write_text(json.dumps({
            "args": {"terminals": "cometty,kitty"}, "versions": {"cometty": "0.1.0", "kitty": "0.47.0"},
        }))
        with redirect_stdout(io.StringIO()):
            report.main(str(out))
        return out

    def test_guide_json_has_chart_specs_from_raw_data(self) -> None:
        charts = {c["id"]: c for c in json.loads((self.render() / "guide.json").read_text())["charts"]}
        self.assertEqual(
            list(charts), ["startup", "idle-cpu", "idle-wakeups", "idle-energy", "throughput", "memory", "latency"]
        )
        startup = charts["startup"]
        self.assertEqual((startup["better"], startup["unit"]), ("lower", "ms"))
        cometty, kitty = startup["bars"]
        self.assertEqual((cometty["terminal"], cometty["label"]), ("cometty", "Cometty"))
        self.assertEqual(cometty["values"], [450.0])
        self.assertEqual(cometty["ranges"], [[400.0, 500.0]])
        # A zero-width spread is dropped rather than drawn.
        self.assertEqual(kitty["ranges"], [None])
        self.assertEqual(charts["throughput"]["better"], "higher")
        self.assertEqual(charts["memory"]["series"], ["fresh", "tabs_2_sgr", "peak"])
        self.assertEqual(charts["memory"]["seriesLabels"]["tabs_2_sgr"], "2 tabs with colored output")
        self.assertEqual(charts["memory"]["bars"][0]["values"], [60.0, 120.0, 180.0])
        self.assertEqual(charts["latency"]["bars"][0]["values"], [20.0, 20.0])

    def test_guide_md_references_charts_and_folds_tables(self) -> None:
        out = self.render()
        guide = (out / "guide.md").read_text()
        ids = [c["id"] for c in json.loads((out / "guide.json").read_text())["charts"]]
        for cid in ids:
            self.assertIn('<BenchChart id="%s" />' % cid, guide)
        self.assertEqual(guide.count("::: details Table"), 5)
        self.assertIn("| Terminal | fresh | 2 tabs with colored output | peak |", guide)
        summary = (out / "summary.md").read_text()
        self.assertNotIn("BenchChart", summary)
        self.assertNotIn(":::", summary)
        self.assertIn("| Terminal | fresh | tabs_2_sgr | peak |", summary)

    def test_guide_combines_terminal_versions_and_observed_grid_sizes(self) -> None:
        out = self.render()
        guide = (out / "guide.md").read_text()
        self.assertIn(
            "## Terminals and grid size\n\n"
            "| Terminal | Version | cols×rows |\n"
            "| --- | --- | --- |\n"
            "| Cometty | 0.1.0 | 90x40, 92x41 |\n"
            "| kitty | 0.47.0 | - |\n",
            guide,
        )
        self.assertNotIn("\n## Grid size\n", guide)


if __name__ == "__main__":
    unittest.main()
