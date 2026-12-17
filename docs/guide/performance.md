---
title: Performance
description: Cross-terminal macOS benchmark results comparing Cometty with Terminal.app, iTerm2, Ghostty, and kitty.
---

# Performance

Measured 2026-12-14T18:05:30Z on Apple M3 Pro, macOS 26.7.3, AC Power; Cometty revision `43c4053`.

Display 120 Hz (max 120 fps), backing scale 2; font Menlo 14; window 1000×700; runs 1.

These benchmarks compare the real macOS applications under matched window, font, history, and configuration settings. Measurements are host-specific—CPU, GPU, display refresh rate, and power source all affect the numbers—so treat them as a snapshot of one Mac rather than a universal ranking. See [Performance measurement](../dev/performance.md) for the methodology, what each suite does and does not include, and how to reproduce a run.

Medians are shown; ranges are min–max across runs.

## Terminals and grid size

| Terminal | Version | cols×rows |
| --- | --- | --- |
| Cometty | 0.4.0 (117) rev 43c4053 | 117x37 |
| Terminal.app | 2.15 (470.2) | 123x38 |
| iTerm2 | 3.7.9 (3.7.9) | 123x39 |
| Ghostty | 1.3.1 (15212) | 117x40 |
| kitty | 0.49.2 (0.49.2) | 117x40 |

Throughput, latency and memory depend on cols×rows; differences come from each terminal's cell metrics, padding and chrome at the same window size.

## Startup

Launch command → first on-screen window / → agent process start.

<BenchChart id="startup" />

::: details Table

| Terminal | window ms | child ms | window range |
| --- | --- | --- | --- |
| Cometty | 412 | 448 | 411-817 |
| Terminal.app | 434 | 502 | 413-452 |
| iTerm2 | 827 | 719 | 778-972 |
| Ghostty | 441 | 472 | 432-446 |
| kitty | 498 | 564 | 489-969 |

:::

## Idle (one window, cursor blink off)

<BenchChart id="idle-cpu" />

<BenchChart id="idle-wakeups" />

<BenchChart id="idle-energy" />

::: details Table

| Terminal | CPU % | CPU range | wakeups/s | energy mW |
| --- | --- | --- | --- | --- |
| Cometty | 0.02 | 0.02-0.02 | 0 | 0.01 |
| Terminal.app | 0.05 | 0.05-0.05 | 1 | 0.08 |
| iTerm2 | 1.47 | 1.47-1.47 | 4 | 2.06 |
| Ghostty | 1.46 | 1.46-1.46 | 155 | 0.65 |
| kitty | 0.14 | 0.14-0.14 | 21 | 0.05 |

:::

## Throughput (DA1-synchronized; parse, not presentation)

MiB/s, median of all samples (higher is better); terminal CPU seconds per MiB in parentheses.

<BenchChart id="throughput" />

::: details Table

| Terminal | ascii | sgr | unicode | scroll_region | redraw |
| --- | --- | --- | --- | --- | --- |
| Cometty | 44.0 (0.027) | 138.4 (0.012) | 27.7 (0.040) | 70.7 (0.018) | 91.4 (0.015) |
| Terminal.app | 38.6 (0.029) | 26.7 (0.052) | 49.3 (0.029) | 40.9 (0.028) | 43.0 (0.027) |
| iTerm2 | 90.3 (0.021) | 13.4 (0.142) | 4.1 (0.382) | 6.2 (0.197) | 72.1 (0.028) |
| Ghostty | 87.9 (0.015) | 74.5 (0.017) | 23.1 (0.046) | 85.7 (0.015) | 83.7 (0.016) |
| kitty | 152.3 (0.007) | 83.5 (0.014) | 118.2 (0.009) | 187.7 (0.006) | 168.1 (0.007) |

:::

## Memory (phys_footprint, MiB, all terminal-owned processes)

Includes GPU/IOSurface memory attributed to the process.

<BenchChart id="memory" />

::: details Table

| Terminal | fresh | ascii_10k | sgr_10k | 10 tabs with colored output | closed_to_1 | peak |
| --- | --- | --- | --- | --- | --- | --- |
| Cometty | 61.7 | 64.6 | 94.1 | 346.0 | 346.4 | 510.5 |
| Terminal.app | 52.3 | 52.8 | 89.5 | 708.0 | 254.7 | 830.0 |
| iTerm2 | 250.2 | 276.9 | 273.6 | 405.5 | 474.6 | 519.5 |
| Ghostty | 165.2 | 187.8 | 196.4 | 792.0 | 422.5 | 820.8 |
| kitty | 146.6 | 183.3 | 185.9 | 525.1 | 202.8 | 632.8 |

:::

## Key → pixel latency (ms)

Post of a synthetic key event → display time of the first captured frame showing the change. Includes capture quantization at the display rate (common to all). `loaded`: another tab floods ASCII output meanwhile. `input` is key post → bytes read by the child.

<BenchChart id="latency" />

::: details Table

| Terminal | mode | p50 | p95 | p99 | max | input p50 | misses | n |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Cometty | idle | 15.7 | 33.7 | 37.3 | 44.5 | 2.06 | 0 | 200 |
| Cometty | loaded | 19.4 | 26.2 | 27.6 | 28.1 | 3.56 | 0 | 200 |
| Terminal.app | idle | 20.9 | 27.6 | 29.5 | 30.2 | 3.13 | 0 | 200 |
| Terminal.app | loaded | 18.7 | 58.4 | 60.6 | 61.3 | 1.16 | 0 | 200 |
| iTerm2 | idle | 28.6 | 43.3 | 46.6 | 49.4 | 5.27 | 0 | 200 |
| iTerm2 | loaded | 76.6 | 128.4 | 143.1 | 144.7 | 32.67 | 0 | 200 |
| Ghostty | idle | 25.0 | 32.4 | 36.3 | 40.8 | 3.80 | 0 | 200 |
| Ghostty | loaded | 23.1 | 28.3 | 32.6 | 34.9 | 1.55 | 0 | 200 |
| kitty | idle | 13.2 | 19.7 | 25.7 | 26.6 | 2.92 | 0 | 200 |
| kitty | loaded | 12.4 | 18.4 | 21.6 | 24.0 | 1.41 | 0 | 200 |

:::
