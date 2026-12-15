# Developer entry points for cometty. Run `make help` for the target index.
#
# The recipes wrap the commands documented in AGENTS.md and docs/dev/development.md;
# keep those references authoritative when commands change. Stay compatible with
# GNU Make 3.81 (the macOS system make): no .SHELLFLAGS or newer features.
SHELL := /bin/bash
.DEFAULT_GOAL := help
.SUFFIXES:

CARGO ?= cargo
CARGO_FLAGS ?= --locked

RUN_ARGS ?=
FILTER ?=
TEST_ARGS ?=

BENCH_OUT ?=
COMPARE_TERMINALS ?=
COMPARE_SUITES ?=
COMPARE_RUNS ?=
COMPARE_OUT ?=
COMPARE_ARGS ?=
COMPARE_FLAGS = $(if $(strip $(COMPARE_TERMINALS)),--terminals '$(COMPARE_TERMINALS)') $(if $(strip $(COMPARE_SUITES)),--suites '$(COMPARE_SUITES)') $(if $(strip $(COMPARE_RUNS)),--runs '$(COMPARE_RUNS)') $(if $(strip $(COMPARE_OUT)),--out '$(COMPARE_OUT)') $(COMPARE_ARGS)

IDLE_SCENARIOS ?=
IDLE_OUT ?=
IDLE_ARGS ?=
IDLE_FLAGS = $(if $(strip $(IDLE_SCENARIOS)),--scenarios '$(IDLE_SCENARIOS)') $(IDLE_ARGS) $(if $(strip $(IDLE_OUT)),'$(IDLE_OUT)')

PROFILE_TEMPLATE ?= Allocations
PROFILE_TIME ?= 60s
PROFILE_OUT ?= target/profile/allocations.trace
PROFILE_ARGS ?=
CAPTURE_ARGS ?=

BUNDLE_ARCH ?= universal
BUNDLE_IDENTITY ?=
BUNDLE_NOTARY ?=

RELEASE_BUMP ?= auto
RELEASE_VERSION ?=
RELEASE_DRY_RUN ?=
RELEASE_SKIP_VERIFY ?=
RELEASE_REMOTE ?= origin
RELEASE_ALLOW_BRANCH ?=
RELEASE_YES ?=
RELEASE_WATCH ?=
RELEASE_FLAGS = $(if $(strip $(RELEASE_VERSION)),--version '$(RELEASE_VERSION)',--bump '$(RELEASE_BUMP)') --remote '$(RELEASE_REMOTE)' $(if $(strip $(RELEASE_ALLOW_BRANCH)),--allow-branch) $(if $(strip $(RELEASE_DRY_RUN)),--dry-run) $(if $(strip $(RELEASE_SKIP_VERIFY)),--no-verify) $(if $(strip $(RELEASE_YES)),--yes) $(if $(strip $(RELEASE_WATCH)),--watch)

# Every target is a command rather than an artifact name.
.PHONY: help build release changelog run run-release test test-release test-scripts check clippy fmt \
	fmt-check diff-check verify bench bench-compare bench-idle probe-scheduling probe-retained-glyphs \
	probe-uploads profile bundle capture-demo deps clean docs-install docs-dev docs-build docs-preview \
	docs-check docs-deploy

help: ## Show this target index
	@printf 'Usage: make <target> [VAR=value]\n\nTargets:\n'
	@awk 'BEGIN { FS = ":.*## " } /^[a-zA-Z0-9_-]+:.*## / { printf "  %-24s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)
	@printf '\nExamples:\n'
	@printf '  make test FILTER=grid::history::\n'
	@printf '  make changelog\n'
	@printf '  make release RELEASE_DRY_RUN=1\n'
	@printf '  make release RELEASE_VERSION=0.3.0\n'
	@printf '  make bench BENCH_OUT=target/perf/run1\n'
	@printf '  make bench-compare COMPARE_TERMINALS=cometty,ghostty COMPARE_SUITES=throughput,memory COMPARE_RUNS=1\n'
	@printf '  make bench-idle IDLE_SCENARIOS=blink,steady IDLE_ARGS="--seconds 60"\n'
	@printf '  make profile PROFILE_TEMPLATE="Time Profiler" PROFILE_TIME=60s PROFILE_OUT=target/profile/cpu.trace\n'
	@printf '  make bundle BUNDLE_IDENTITY="Developer ID Application: ..." BUNDLE_NOTARY=profile-name\n'

build: ## Build the debug binary
	$(CARGO) build $(CARGO_FLAGS)

run: ## Launch the GUI (needs a display and GPU)
	$(CARGO) run $(CARGO_FLAGS) -- $(RUN_ARGS)

run-release: ## Launch the optimized GUI (needs a display and GPU)
	$(CARGO) run --release $(CARGO_FLAGS) -- $(RUN_ARGS)

test: ## Run tests (FILTER=..., TEST_ARGS=...)
	$(CARGO) test --workspace $(CARGO_FLAGS) $(FILTER) $(if $(strip $(TEST_ARGS)),-- $(TEST_ARGS))

test-release: ## Run tests in release mode (FILTER=..., TEST_ARGS=...)
	$(CARGO) test --release $(CARGO_FLAGS) $(FILTER) $(if $(strip $(TEST_ARGS)),-- $(TEST_ARGS))

test-scripts: ## Run syntax and offline unit tests for scripts
	sh -n install.sh
	sh -n scripts/demo/session.sh
	python3 -B -m unittest discover -s scripts -p 'test_*.py'

check: ## Type-check the crate
	$(CARGO) check $(CARGO_FLAGS)

clippy: ## Lint every target with warnings denied
	$(CARGO) clippy --workspace --all-targets $(CARGO_FLAGS) -- -D warnings

fmt: ## Rewrite formatting (not used by verify)
	$(CARGO) fmt --all

fmt-check: ## Check formatting without rewriting
	$(CARGO) fmt --all --check

diff-check: ## Reject whitespace errors and conflict markers in the diff
	git diff --check

verify: test test-scripts check clippy fmt-check diff-check ## Local gate: the AGENTS.md routine

bench: ## Headless release benchmark; BENCH_OUT=dir (see docs/dev/performance.md)
	bash scripts/bench-headless.sh $(BENCH_OUT)

bench-compare: ## macOS GUI comparison vs other terminals; COMPARE_TERMINALS=, COMPARE_SUITES=, COMPARE_RUNS=, COMPARE_OUT=, COMPARE_ARGS=
	bash scripts/compare/compare.sh $(COMPARE_FLAGS)

bench-idle: ## macOS GUI idle CPU/wakeup/energy probe with counters; IDLE_SCENARIOS=, IDLE_OUT=, IDLE_ARGS=
	$(CARGO) build --release $(CARGO_FLAGS)
	python3 scripts/compare/idle-probe.py --perf $(IDLE_FLAGS)

probe-scheduling: ## Opt-in probe: fair scheduling under load
	COMETTY_PERF=0 $(CARGO) test --release $(CARGO_FLAGS) pty::tests::fair_drain_under_load -- --ignored --exact --nocapture --test-threads=1

probe-retained-glyphs: ## Opt-in GPU probe: retained glyph preparation
	$(CARGO) test --release $(CARGO_FLAGS) renderer::gpu_tests::retained_glyphs_match_fresh_preparation_after_atlas_churn -- --ignored --exact --nocapture --test-threads=1

probe-uploads: ## Opt-in GPU probe: failed-upload cleanup and recovery
	$(CARGO) test --release $(CARGO_FLAGS) renderer::gpu_tests::failed_frame_uploads_are_reclaimed_and_recover -- --ignored --exact --nocapture --test-threads=1

profile: ## macOS Instruments trace; PROFILE_TEMPLATE=, PROFILE_TIME=, PROFILE_OUT=, PROFILE_ARGS=
	CARGO_PROFILE_RELEASE_DEBUG=1 COMETTY_PERF=1 bash scripts/profile-macos.sh --template '$(PROFILE_TEMPLATE)' --time-limit $(PROFILE_TIME) --output $(PROFILE_OUT) -- $(PROFILE_ARGS)

release: ## Preview changelog, confirm version, verify, commit, tag, push (RELEASE_VERSION=, RELEASE_BUMP=, RELEASE_DRY_RUN=1, RELEASE_WATCH=1)
	python3 scripts/release.py $(RELEASE_FLAGS)

changelog: ## Preview Conventional Commits release notes since the last tag
	python3 scripts/release.py changelog

bundle: ## Build macOS .app + zip; BUNDLE_ARCH=, BUNDLE_IDENTITY=, BUNDLE_NOTARY=
	bash scripts/bundle-macos.sh --arch $(BUNDLE_ARCH) $(if $(BUNDLE_IDENTITY),--identity '$(BUNDLE_IDENTITY)') $(if $(BUNDLE_NOTARY),--notary-profile '$(BUNDLE_NOTARY)')

capture-demo: ## Record docs landing-page demo GIF (macOS; needs display, ffmpeg, Accessibility, Screen Recording)
	python3 -B scripts/capture_demo.py $(CAPTURE_ARGS)

deps: ## Inspect locked feature resolution for parser/GPU dependencies
	$(CARGO) tree $(CARGO_FLAGS) -e features -i vte
	$(CARGO) tree $(CARGO_FLAGS) -e features -i cosmic-text

clean: ## Remove Cargo build artifacts (including target/perf and traces)
	$(CARGO) clean

docs-install: ## Install documentation site dependencies (docs/)
	npm --prefix docs install

docs-dev: ## Run documentation site dev server (docs/)
	npm --prefix docs run docs:dev

docs-build: ## Build static documentation site into docs/.vitepress/dist
	npm --prefix docs run docs:build

docs-preview: ## Preview built documentation site (docs/)
	npm --prefix docs run docs:preview

docs-check: ## Build docs and validate Cloudflare Workers config (dry run)
	npm --prefix docs run docs:build
	npm --prefix docs run docs:deploy:dry-run

docs-deploy: docs-build ## Build and deploy documentation site to Cloudflare Workers
	npm --prefix docs run docs:deploy
