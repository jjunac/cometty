#!/usr/bin/env python3
"""Render OUT/summary.md, OUT/guide.md, OUT/guide.json (and summary.csv) from OUT/raw/*.jsonl.

guide.json holds the bar-chart specs that the docs site's <BenchChart> renders;
guide.md references them by id.

Medians across runs/samples; spreads are min-max. Usage: report.py OUT
"""
import csv
import glob
import json
import math
import os
import re
import statistics
import sys

DISPLAY_NAMES = {
    "cometty": "Cometty",
    "terminal": "Terminal.app",
    "iterm2": "iTerm2",
    "ghostty": "Ghostty",
    "kitty": "kitty",
}

GUIDE_DESCRIPTION = (
    "Cross-terminal macOS benchmark results comparing Cometty with "
    "Terminal.app, iTerm2, Ghostty, and kitty."
)


def med(xs):
    xs = [x for x in xs if x is not None and not (isinstance(x, float) and math.isnan(x))]
    return statistics.median(xs) if xs else None


def pct(xs, p):
    xs = sorted(xs)
    if not xs:
        return None
    k = (len(xs) - 1) * p / 100
    lo, hi = int(math.floor(k)), int(math.ceil(k))
    return xs[lo] + (xs[hi] - xs[lo]) * (k - lo)


def fmt(v, digits=1):
    if v is None:
        return "-"
    return ("%%.%df" % digits) % v


def load(out):
    recs = {}
    for path in sorted(glob.glob(os.path.join(out, "raw", "*.jsonl"))):
        with open(path) as f:
            for line in f:
                r = json.loads(line)
                recs.setdefault(r["terminal"], []).append(r)
    return recs


def environment(out):
    """Host facts from compare.sh's environment.txt (missing for hand-made dirs)."""
    path = os.path.join(out, "environment.txt")
    if not os.path.exists(path):
        return {}
    env = {}
    with open(path) as f:
        for line in f:
            line = line.strip()
            key, sep, value = line.partition("=")
            if sep and key in ("utc", "revision"):
                env[key] = value
            elif line.startswith("ProductVersion:"):
                env["macos"] = line.split(":", 1)[1].strip()
            elif line.startswith("Apple ") or line.startswith("Intel"):
                env.setdefault("cpu", line)
            elif line.startswith("Now drawing from"):
                env["power"] = line.replace("Now drawing from", "").strip(" '")
    return env


def ok(recs, term, suite):
    return [r["data"] for r in recs.get(term, []) if r["suite"] == suite and r["ok"]]


def table(head, rows):
    out = ["| " + " | ".join(head) + " |", "| " + " | ".join(["---"] * len(head)) + " |"]
    out += ["| " + " | ".join(str(c) for c in row) + " |" for row in rows]
    return "\n".join(out) + "\n"


def label(term):
    return DISPLAY_NAMES.get(term, term)


def memory_label(checkpoint):
    match = re.fullmatch(r"tabs_(\d+)_sgr", checkpoint)
    if not match:
        return checkpoint
    tabs = int(match[1])
    return "%d %s with colored output" % (tabs, "tab" if tabs == 1 else "tabs")


def window_text(geometry):
    if isinstance(geometry, dict) and geometry.get("w") and geometry.get("h"):
        return "%s×%s" % (geometry["w"], geometry["h"])
    return str(geometry)


def main(out):
    recs = load(out)
    meta = {}
    if os.path.exists(os.path.join(out, "meta.json")):
        with open(os.path.join(out, "meta.json")) as f:
            meta = json.load(f)
    terms = [t for t in meta.get("args", {}).get("terminals", "").split(",") if t in recs] or sorted(recs)
    md, gmd, flat, charts = [], [], [], []

    def add(term, suite, metric, value):
        if value is not None:
            flat.append({"terminal": term, "suite": suite, "metric": metric, "value": value})

    def add_table(head, rows, guide_label=True, details=False, guide_head=None):
        md.append(table(head, rows))
        grows = [[label(r[0])] + list(r[1:]) for r in rows] if guide_label else rows
        rendered = table(guide_head if guide_head is not None else head, grows)
        if details:
            gmd.append("::: details Table\n\n" + rendered + "\n:::\n")
        else:
            gmd.append(rendered)

    def add_chart(cid, title, unit, better, series, bars, digits=1, whisker=None, series_labels=None):
        """bars: [(term, [value per series], [(lo, hi) or None per series])]."""
        bars = [b for b in bars if any(v is not None for v in b[1])]
        if not bars:
            return

        def r(v):
            return None if v is None else round(v, 4)

        def rng(x):
            # Single-run spreads (lo == hi) carry no information.
            return [r(x[0]), r(x[1])] if x and None not in x and r(x[0]) != r(x[1]) else None
        charts.append({
            "id": cid, "title": title, "unit": unit, "better": better, "digits": digits,
            "whisker": whisker, "series": series,
            "bars": [{"terminal": t, "label": label(t), "values": [r(v) for v in vals],
                      "ranges": [rng(x) for x in rngs]} for t, vals, rngs in bars],
        })
        if series_labels:
            charts[-1]["seriesLabels"] = series_labels
        gmd.append('<BenchChart id="%s" />\n' % cid)

    def add_body(text):
        md.append(text)
        gmd.append(text)

    md.append("# Terminal comparison\n")
    gmd.extend([
        "---",
        "title: Performance",
        "description: %s" % GUIDE_DESCRIPTION,
        "---",
        "",
        "# Performance",
        "",
    ])
    env = environment(out)
    if env:
        md.append("Measured %s on %s, macOS %s, %s; cometty revision `%s`. Raw data: `%s`.\n" % (
            env.get("utc", "?"), env.get("cpu", "?"), env.get("macos", "?"), env.get("power", "?"),
            env.get("revision", "?")[:7], os.path.relpath(out)))
        gmd.append("Measured %s on %s, macOS %s, %s; Cometty revision `%s`.\n" % (
            env.get("utc", "?"), env.get("cpu", "?"), env.get("macos", "?"), env.get("power", "?"),
            env.get("revision", "?")[:7]))
        if "Battery" in env.get("power", ""):
            warning = "> **Warning:** measured on battery power; CPU and GPU may have been throttled.\n"
            md.append(warning)
            gmd.append(warning)
    d = meta.get("display", {})
    md.append("Display %s Hz (max %s fps), backing scale %s; font %s; window %s; runs %s.\n" % (
        d.get("mode_refresh_hz"), d.get("max_fps"), d.get("backing_scale"), meta.get("font"),
        meta.get("geometry"), meta.get("args", {}).get("runs")))
    gmd.append("Display %s Hz (max %s fps), backing scale %s; font %s; window %s; runs %s.\n" % (
        d.get("mode_refresh_hz"), d.get("max_fps"), d.get("backing_scale"), meta.get("font"),
        window_text(meta.get("geometry")), meta.get("args", {}).get("runs")))
    md.append("Host-specific measurements; see docs/dev/performance.md for what each number does and "
              "does not include. Medians; ranges are min-max across runs.\n")
    gmd.append(
        "These benchmarks compare the real macOS applications under matched window, font, history, "
        "and configuration settings. Measurements are host-specific—CPU, GPU, display refresh rate, "
        "and power source all affect the numbers—so treat them as a snapshot of one Mac rather than "
        "a universal ranking. See [Performance measurement](../dev/performance.md) for the "
        "methodology, what each suite does and does not include, and how to reproduce a run.\n")
    gmd.append("Medians are shown; ranges are min–max across runs.\n")
    versions = {t: meta.get("versions", {}).get(t, "?") for t in terms}
    md.append("## Terminals\n")
    md.append(table(["Terminal", "Version"], versions.items()))

    # Geometry actually obtained.
    geo = []
    for t in terms:
        sizes = set()
        for r in recs[t]:
            if r["ok"]:
                tty = r["data"].get("tty")
                if tty:
                    sizes.add("%dx%d" % (tty["cols"], tty["rows"]))
        geo.append([t, ", ".join(sorted(sizes)) or "-"])
    grid_note = ("Throughput, latency and memory depend on cols×rows; differences "
                 "come from each terminal's cell metrics, padding and chrome at the same window size.\n")
    md.extend(["## Grid size\n", grid_note, table(["Terminal", "cols×rows"], geo)])
    gmd.extend(["## Terminals and grid size\n",
                table(["Terminal", "Version", "cols×rows"],
                      [(label(t), versions[t], size) for t, size in geo]),
                grid_note])

    rows, bars = [], []
    for t in terms:
        cyc = [c for s in ok(recs, t, "startup") for c in s["cycles"]]
        if not cyc:
            continue
        w, ag = [c["window_s"] * 1000 for c in cyc], [c["agent_s"] * 1000 for c in cyc]
        rows.append([t, fmt(med(w), 0), fmt(med(ag), 0), "%s-%s" % (fmt(min(w), 0), fmt(max(w), 0))])
        bars.append((t, [med(w)], [(min(w), max(w))]))
        add(t, "startup", "window_ms", med(w))
        add(t, "startup", "agent_ms", med(ag))
    if rows:
        add_body("## Startup\n\nLaunch command → first on-screen window / → agent process start.\n")
        add_chart("startup", "Time to first window", "ms", "lower", ["window"], bars, 0,
                  "min–max across launches")
        add_table(["Terminal", "window ms", "child ms", "window range"], rows, details=True)

    rows, cpu_bars, wk_bars, en_bars = [], [], [], []
    for t in terms:
        s = ok(recs, t, "idle")
        if not s:
            continue
        cpu, wk, en = [x["cpu_pct"] for x in s], [x["wakeups_s"] for x in s], [x["energy_mj_s"] for x in s]
        rows.append([t, fmt(med(cpu), 2), "%s-%s" % (fmt(min(cpu), 2), fmt(max(cpu), 2)),
                     fmt(med(wk), 0), fmt(med(en), 2)])
        cpu_bars.append((t, [med(cpu)], [(min(cpu), max(cpu))]))
        wk_bars.append((t, [med(wk)], [(min(wk), max(wk))]))
        en_bars.append((t, [med(en)], [(min(en), max(en))]))
        add(t, "idle", "cpu_pct", med(cpu))
        add(t, "idle", "wakeups_s", med(wk))
        add(t, "idle", "energy_mw", med(en))
    if rows:
        add_body("## Idle (one window, cursor blink off)\n")
        add_chart("idle-cpu", "Idle CPU", "%", "lower", ["CPU"], cpu_bars, 2, "min–max across runs")
        add_chart("idle-wakeups", "Idle wakeups", "/s", "lower", ["wakeups"], wk_bars, 0,
                  "min–max across runs")
        add_chart("idle-energy", "Idle energy", "mW", "lower", ["energy"], en_bars, 2,
                  "min–max across runs")
        add_table(["Terminal", "CPU %", "CPU range", "wakeups/s", "energy mW"], rows, details=True)

    wls = []
    for t in terms:
        for s in ok(recs, t, "throughput"):
            for w in s["workloads"]:
                if w not in wls:
                    wls.append(w)
    if wls:
        add_body("## Throughput (DA1-synchronized; parse, not presentation)\n")
        add_body("MiB/s, median of all samples (higher is better); terminal CPU seconds per MiB in "
                 "parentheses.\n")
        rows, bars = [], []
        for t in terms:
            row, vals = [t], []
            for w in wls:
                samples = [x for s in ok(recs, t, "throughput") for x in s["workloads"].get(w, {}).get("samples", [])]
                rate = med([x["mib_s"] for x in samples if x["ok"]])
                cpu = med([x["terminal"]["cpu_ns"] / 1e9 / (x["bytes"] / 2**20) for x in samples if x["ok"]])
                bad = sum(1 for x in samples if not x["ok"])
                row.append("%s (%s)%s" % (fmt(rate), fmt(cpu, 3), " ⚠%d timeouts" % bad if bad else ""))
                vals.append(rate)
                add(t, "throughput", w + "_mib_s", rate)
                add(t, "throughput", w + "_cpu_s_per_mib", cpu)
            rows.append(row)
            bars.append((t, vals, [None] * len(wls)))
        add_chart("throughput", "Parse throughput", "MiB/s", "higher", wls, bars)
        add_table(["Terminal"] + wls, rows, details=True)

    labels = []
    for t in terms:
        for s in ok(recs, t, "memory"):
            for p in s["points"]:
                if p["label"] not in labels:
                    labels.append(p["label"])
    if labels:
        add_body("## Memory (phys_footprint, MiB, all terminal-owned processes)\n")
        md.append("Includes GPU/IOSurface memory attributed to the process. `footprint/` has the "
                  "per-category breakdown for every checkpoint.\n")
        gmd.append("Includes GPU/IOSurface memory attributed to the process.\n")
        rows, bars = [], []
        for t in terms:
            row, vals = [t], {}
            for lb in labels:
                v = med([p["footprint"] / 2**20 for s in ok(recs, t, "memory") for p in s["points"] if p["label"] == lb])
                row.append(fmt(v))
                vals[lb] = v
                add(t, "memory", lb + "_mib", v)
            peak = med([max(p["peak"] for p in s["points"]) / 2**20 for s in ok(recs, t, "memory")])
            row.append(fmt(peak))
            vals["peak"] = peak
            add(t, "memory", "peak_mib", peak)
            rows.append(row)
            bars.append((t, vals, None))
        # Chart the first checkpoint, the filled-tabs one, and the peak; the table keeps all.
        series = [labels[0]] + [lb for lb in labels if lb.startswith("tabs_")][:1] + ["peak"]
        display_labels = {lb: memory_label(lb) for lb in labels}
        add_chart("memory", "Memory footprint", "MiB", "lower", series,
                  [(t, [v.get(lb) for lb in series], [None] * len(series)) for t, v, _ in bars],
                  series_labels={lb: display_labels[lb] for lb in series
                                 if lb in display_labels and display_labels[lb] != lb})
        add_table(["Terminal"] + labels + ["peak"], rows, details=True,
                  guide_head=["Terminal"] + [display_labels[lb] for lb in labels] + ["peak"])

    rows, bars = [], []
    for t in terms:
        p50s, p95s = [], []
        for mode in ("idle", "loaded"):
            runs = [s[mode] for s in ok(recs, t, "latency") if mode in s]
            if not runs:
                continue
            ms = [x["ms"] for r in runs for x in r["samples"] if "ms" in x]
            inp = [x["input_ms"] for r in runs for x in r["samples"] if "input_ms" in x]
            misses = sum(r["misses"] for r in runs)
            rows.append([t, mode, fmt(pct(ms, 50)), fmt(pct(ms, 95)), fmt(pct(ms, 99)),
                         fmt(max(ms) if ms else None), fmt(pct(inp, 50), 2), misses, len(ms)])
            for p in (50, 95, 99):
                add(t, "latency_" + mode, "p%d_ms" % p, pct(ms, p))
        for mode in ("idle", "loaded"):
            runs = [s[mode] for s in ok(recs, t, "latency") if mode in s]
            ms = [x["ms"] for r in runs for x in r["samples"] if "ms" in x]
            p50s.append(pct(ms, 50))
            p95s.append((pct(ms, 50), pct(ms, 95)) if ms else None)
        bars.append((t, p50s, p95s))
    if rows:
        add_body("## Key → pixel latency (ms)\n")
        add_body("Post of a synthetic key event → display time of the first captured frame showing "
                 "the change. Includes capture quantization at the display rate (common to all). "
                 "`loaded`: another tab floods ASCII output meanwhile. `input` is key post → bytes "
                 "read by the child.\n")
        add_chart("latency", "Key → pixel latency (p50)", "ms", "lower", ["idle", "loaded"], bars,
                  1, "p50–p95")
        add_table(["Terminal", "mode", "p50", "p95", "p99", "max", "input p50", "misses", "n"], rows,
                  details=True)

    fails = [(t, r["run"], r["suite"], r["error"]) for t in terms for r in recs[t] if not r["ok"]]
    if fails:
        add_body("## Failures\n")
        add_table(["Terminal", "run", "suite", "error"], [list(f) for f in fails])

    with open(os.path.join(out, "summary.md"), "w") as f:
        f.write("\n".join(md))
    with open(os.path.join(out, "guide.md"), "w") as f:
        f.write("\n".join(gmd))
    with open(os.path.join(out, "guide.json"), "w") as f:
        json.dump({
            "measured": env.get("utc"), "cpu": env.get("cpu"), "macos": env.get("macos"),
            "revision": (env.get("revision") or "")[:7] or None, "charts": charts,
        }, f, indent=1, ensure_ascii=False)
        f.write("\n")
    with open(os.path.join(out, "summary.csv"), "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=["terminal", "suite", "metric", "value"])
        w.writeheader()
        w.writerows(flat)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
