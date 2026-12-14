---
name: codiris
description: Audit Java, Python, and Rust repositories for complexity, token bloat, AST clones, import cycles, and refactor blast radius using the codiris CLI without overflowing context windows. Use when exploring a codebase, finding refactoring hotspots, mapping module dependencies, or planning architectural work.
---

# Auditing Codebases Efficiently with `codiris`

Use `codiris`'s bounded query subcommands (compact JSON by default). **Do not** run unbounded `codiris --format json` on a whole repository—it dumps every file, function, unit, and clone at once.

## Workflow (2 steps first, then targeted slices)

### 1. Start with the fixed-budget triage brief
```bash
codiris summary . --top 10 --exclude-tests
```
- Returns totals (source vs. test split), language summary, top directory rollups (`--dir-depth 2`), top `safe_targets` and `high_risk_cores` (with their top 3 import drivers), worst cycles, clone summary, and corpus noise.
- Pass `--no-noise` to skip the non-code searchable walk when you only need code structure.
- Omit `--exclude-tests` when auditing test suites or test-file duplication.

### 2. Drill into candidate files or directories with repo context
```bash
codiris inspect src/path/to/file.rs --root . --limit 25
codiris inspect src/subsystem --root . --limit 25
```
- Scans `--root` for full graph/clone/hotspot context, but outputs **only** the dossier for the target.
- Gives `imports` (heaviest read-closure drivers first), `imported_by` (reverse dependents / blast radius), `barrel_chains`, `cycle_peers`, top `units`/`functions_detail`, and `clones` touching the target.
- Inspect before opening raw source files so you know blast radius and coupling first.

### 3. Pull filtered, bounded slices when needed
```bash
codiris list files . --sort cognitive --limit 15 --fields path,tokens,fan_in,cognitive --exclude-tests
codiris list dirs . --sort coupling --limit 15 --format tsv
codiris list functions . --path src/core --sort cognitive --limit 15
codiris list clones . --sort duplicated_lines --limit 10
codiris list cycles . --limit 10
codiris list noise . --limit 10
```
- Valid kinds: `files`, `functions`, `units`, `clones`, `dirs`, `cycles`, `noise`.
- Responses wrap items in `{"items":[...],"total":N,"returned":K,"offset":0,"limit":L,"truncated":bool}`. Always check `truncated` before assuming a list is complete.
- Use `--fields` (and `--format tsv` for flat rankings) to keep outputs minimal.

## Planning & Guardrails

- **Safe vs. risky hotspots:** Prefer `safe_targets` (high friction, low `fan_in`) for bounded refactors; treat `high_risk_cores` (high `fan_in`) as human-led, test-first work.
- **Check churn before prioritizing:** `codiris` is strictly static. When ranking which hotspot to tackle first, cross-check the top candidates against recent git activity (`git log --since="90 days ago" --stat -- <path>`).
- **Respect guardrails:** Every hotspot includes baseline `guardrails` (`in_cycle`, `local_import_ratio`, `barrel_depth`, `fan_out`, `statements`, `functions`, `comment_lines`)—avoid refactors that shrink tokens by deleting comments or scattering code across files.
- **Note on `--exclude-tests`:** Filters by conventional test file paths (`tests/`, `*_test.rs`, `test_*.py`, `*Test.java`). Inline Rust `#[cfg(test)]` modules remain in their enclosing source file (their imports are already excluded from the graph).

## Discovery & Errors

- Run `codiris schema` or `codiris schema <summary|inspect|list|schema>` to inspect exact flags, allowed `--sort` keys, `--fields`, and exit codes offline.
- Errors emit a single-line JSON envelope on stderr (`{"error":{"kind":...,"message":...,"hint":...}}`): exit `2` invalid argument, `3` invalid/unsafe path, `4` target not found, `1` I/O error.
