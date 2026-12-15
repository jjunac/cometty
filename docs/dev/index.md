# Developer Documentation

This section covers the technical architecture, subsystem design, verification gates, and performance diagnostics for maintaining and contributing to **cometty**.

> Looking for user documentation? Head over to the [User Guide](../guide/index.md) or [Configuration Reference](../guide/configuration.md).

## Getting started as a contributor

Start with [CONTRIBUTING.md](../../CONTRIBUTING.md) for platform prerequisites, building from source, and the local verification suite (`make verify`), and read [AGENTS.md](../../AGENTS.md) for the repository working map and critical invariants.

## Subsystem map

| Document | Read it when working on… |
| --- | --- |
| [Development & verification](development.md) | Building, CI checks, test coverage, manual verification checklists, macOS bundling, or releasing |
| [Architecture](architecture.md) | Ownership, event flow, scheduling, settings metadata & persistence, session restore, or logging |
| [Terminal model](terminal.md) | Escape parsing, Unicode cells, row identity, compact logical-line history, resize reflow, `OSC 133`, or `OSC 7501` |
| [PTY transport and lifecycle](pty.md) | Backpressure, input admission, fair draining, or supervised process shutdown |
| [Rendering](rendering.md) | Text shaping, cache invalidation, pixel geometry, split-pane layout, or GPU resource lifetimes |
| [Interaction](interaction.md) | Keyboard/IME focus, pointer repaint rules, search, selection, hyperlinks, tab drag, or close confirmation |
| [Updates](update.md) | Release checks, download verification, staging lock, in-place macOS bundle swap, or the trust model |
| [Memory](memory.md) | Storage budgets, retained capacity, known gaps, or native memory diagnostics |
| [Performance](performance.md) | Release benchmarks, phase counters, profiling, or interpreting comparison results |
| [Idle CPU and energy](idle.md) | Idle wakeups, frame sources, per-frame costs, the reduction plan, and shipped fixes |
| [Throughput fixes and diagnosis](throughput.md) | Shipped throughput fixes, same-host validation, remaining limits, and the preserved investigation baseline |
| [Roadmap](../../ROADMAP.md) | Planned features and proposed designs (not yet implemented) |

## Keeping these documents useful

These pages describe the current implementation, its rationale, and its invariants—not a chronological optimization diary. Source files and tests are linked by path rather than changeable line numbers.

- **Developer docs (`docs/dev/`):** Update the relevant subsystem page whenever a technical decision, limit, cache key, state machine, or lifecycle invariant changes; keep proposed work explicitly separate from implemented behavior.
- **User docs (`docs/guide/`):** Update the relevant user guide or configuration page whenever user-visible behavior, workflows, keyboard/mouse shortcuts, CLI flags, UI controls, or configuration options change.

Historical studies and before/after timing tables are not current guarantees. Use Git history for that investigation record and the committed harness for new measurements. Benchmark artifacts under `target/` are disposable, not prerequisites for understanding or validating the design.
