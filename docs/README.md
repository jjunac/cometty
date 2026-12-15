# Documentation

The root [README](../README.md) is the quick overview for installing and using **cometty**. This directory powers the VitePress documentation site and is split into two sections:

- **[User Documentation (`docs/guide/`)](guide/index.md)** — installation, everyday workflows, tabs & split panes, shell integration, shortcuts, full configuration reference, and troubleshooting.
- **[Developer Documentation (`docs/dev/`)](dev/index.md)** — architecture, subsystem invariants, verification gates, memory budgets, and performance diagnostics.

## User Documentation (`docs/guide/`)

- [Welcome & Overview](guide/index.md)
- [Installation & Launching](guide/installation.md)
- [Tabs, Background Tabs & Split Panes](guide/tabs-and-panes.md)
- [Scrollback, Search & Clickable Links](guide/search-and-links.md)
- [Shell Integration (`OSC 133`, `OSC 7`, `OSC 7501`)](guide/shell-integration.md)
- [Themes, Fonts & Appearance](guide/themes-and-appearance.md)
- [Sessions, Updates & What's New](guide/sessions-and-updates.md)
- [Performance Benchmarks](guide/performance.md)
- [Keyboard & Mouse Shortcuts](guide/shortcuts.md)
- [Configuration Reference](guide/configuration.md)
- [Logs, Safety & Troubleshooting](guide/troubleshooting.md)

## Developer Documentation (`docs/dev/`)

Start with [CONTRIBUTING.md](../CONTRIBUTING.md) for build setup and check commands, and [docs/dev/index.md](dev/index.md) for the full developer overview.

| Document | Read it when working on… |
| --- | --- |
| [Development](dev/development.md) | Building, CI checks, test coverage, manual verification, or releasing |
| [Architecture](dev/architecture.md) | Ownership, event flow, scheduling, settings persistence, session restore, or logging |
| [Terminal model](dev/terminal.md) | Parsing, Unicode cells, row identity, scrollback, resize reflow, `OSC 133`, or `OSC 7501` |
| [PTY transport and lifecycle](dev/pty.md) | Backpressure, input admission, fair draining, or process shutdown |
| [Rendering](dev/rendering.md) | Shaping, cache invalidation, pixel geometry, split panes, or GPU resource lifetimes |
| [Interaction](dev/interaction.md) | Keyboard/IME focus, search, selection, links, tab labels, or close confirmation |
| [Updates](dev/update.md) | Release checks, download verification, staging, the in-place install, or the trust model |
| [Memory](dev/memory.md) | Storage budgets, retained capacity, known gaps, or memory diagnostics |
| [Performance](dev/performance.md) | Release benchmarks, phase counters, profiling, or interpreting results |
| [Idle CPU and energy](dev/idle.md) | Idle wakeups, frame sources, per-frame costs, the reduction plan, and shipped fixes |
| [Throughput fixes and diagnosis](dev/throughput.md) | Shipped fixes, same-host validation, remaining limits, and the preserved investigation baseline |
| [Roadmap](../ROADMAP.md) | Planned features and proposed designs (not yet implemented) |
