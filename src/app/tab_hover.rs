//! Chrome-style tab hover tooltip controller (state machine + off-paint process sampling).
//!
//! Keeps all timing and kernel introspection out of `renderer::tabbar_ui`:
//! - Entering a foreground tab cell (`HoverAnchor::Strip`) or a parked row in
//!   the background-tray popover (`HoverAnchor::Popover`) immediately captures
//!   baseline sample #1 and arms a single `HOVER_DELAY` deadline (no frames
//!   painted while waiting).
//! - When `HOVER_DELAY` elapses, sample #2 produces an accurate initial CPU %
//!   before the card is painted for the first time (no loading flash).
//! - While visible, the card refreshes at `REFRESH_INTERVAL` (1 Hz) and skips
//!   redraws whenever the formatted card snapshot is unchanged.
//! - Leaving a visible card enters a timer-free `Cooling` state so gliding to
//!   an adjacent tab (including across `×` / `↓`) within `GLIDE_GRACE` switches
//!   immediately without waiting another 400 ms, then fills CPU % after a short
//!   `INITIAL_CPU_DELAY` warm-up.
//! - When not hovering a tab, `deadline()` is `None` (zero idle wakeups).

use std::time::{Duration, Instant};

use super::App;
use crate::procinfo::{self, ProcessTreeSample};
use crate::tabbar::{
    HOVER_CARD_MAX_CMD_CHARS, HOVER_CARD_MAX_TITLE_CHARS, HoverAnchor, StripTarget,
    TabHoverCardView, compute_cpu_percent, format_cpu_percent, format_memory_bytes,
    truncate_card_text,
};

/// Delay before showing the hover card on initial hover.
pub(crate) const HOVER_DELAY: Duration = Duration::from_millis(400);
/// Timer-free grace window after leaving a visible card so gliding across
/// `×`/`↓` controls onto an adjacent tab switches immediately.
pub(crate) const GLIDE_GRACE: Duration = Duration::from_millis(300);
/// Short initial CPU measurement window after an immediate tab-to-tab glide.
pub(crate) const INITIAL_CPU_DELAY: Duration = Duration::from_millis(250);
/// Live refresh cadence while a hover card remains visible.
pub(crate) const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

/// Sampled kernel/process facts for one hovered tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabProcessSample {
    pub command: Option<String>,
    pub running: bool,
    pub tree: Option<ProcessTreeSample>,
}

#[derive(Default)]
enum Phase {
    #[default]
    Hidden,
    /// Card just closed because the pointer left a hovered tab. Checked on the
    /// next hover entry only; schedules no event-loop timer.
    Cooling { hidden_at: Instant },
    /// Waiting `HOVER_DELAY` before painting, holding baseline sample #1.
    Pending {
        target: HoverAnchor,
        baseline: TabProcessSample,
        sampled_at: Instant,
        show_at: Instant,
    },
    /// Card is visible and refreshes periodically while hovered.
    Visible {
        target: HoverAnchor,
        sample: TabProcessSample,
        sampled_at: Instant,
        cpu_percent: Option<f32>,
        next_sample_at: Instant,
        last_view: Option<TabHoverCardView>,
    },
}

/// Pure, toolkit-free hover-card controller owned by [`App`].
#[derive(Default)]
pub(crate) struct TabHoverState {
    phase: Phase,
    /// Target dismissed by a click or keystroke while the pointer remained on
    /// that tab; stays suppressed until the pointer leaves or enters another tab.
    suppressed: Option<HoverAnchor>,
}

impl TabHoverState {
    fn active_target(&self) -> Option<HoverAnchor> {
        match self.phase {
            Phase::Pending { target, .. } | Phase::Visible { target, .. } => Some(target),
            Phase::Hidden | Phase::Cooling { .. } => None,
        }
    }

    /// Next event-loop wake required by the hover card, or `None` at idle.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        match self.phase {
            Phase::Pending { show_at, .. } => Some(show_at),
            Phase::Visible { next_sample_at, .. } => Some(next_sample_at),
            Phase::Hidden | Phase::Cooling { .. } => None,
        }
    }

    /// Update hover state from the latest hovered target. Returns `true` when
    /// a redraw is needed to show, switch, or hide the card.
    pub(crate) fn on_hover(
        &mut self,
        target: Option<HoverAnchor>,
        now: Instant,
        mut sampler: impl FnMut(u64) -> Option<TabProcessSample>,
    ) -> bool {
        if let Some(suppressed) = self.suppressed {
            if target == Some(suppressed) {
                return false;
            }
            self.suppressed = None;
        }
        let Some(next) = target else {
            return match self.phase {
                Phase::Visible { .. } => {
                    self.phase = Phase::Cooling { hidden_at: now };
                    true
                }
                Phase::Pending { .. } => {
                    self.phase = Phase::Hidden;
                    false
                }
                Phase::Hidden | Phase::Cooling { .. } => false,
            };
        };
        if self.active_target() == Some(next) {
            return false;
        }
        let was_visible = matches!(self.phase, Phase::Visible { .. });
        let glide = was_visible
            || matches!(
                self.phase,
                Phase::Cooling { hidden_at }
                    if now.saturating_duration_since(hidden_at) <= GLIDE_GRACE
            );
        let Some(sample) = sampler(next.tab_id()) else {
            self.phase = Phase::Hidden;
            return was_visible;
        };
        if glide {
            self.phase = Phase::Visible {
                target: next,
                sample,
                sampled_at: now,
                cpu_percent: None,
                next_sample_at: now + INITIAL_CPU_DELAY,
                last_view: None,
            };
            true
        } else {
            self.phase = Phase::Pending {
                target: next,
                baseline: sample,
                sampled_at: now,
                show_at: now + HOVER_DELAY,
            };
            false
        }
    }

    /// Advance a due hover-delay or refresh deadline. Returns `true` when the
    /// visible card appeared, changed, or disappeared and needs a redraw.
    pub(crate) fn tick(
        &mut self,
        now: Instant,
        is_valid: impl Fn(HoverAnchor) -> bool,
        mut sampler: impl FnMut(u64) -> Option<TabProcessSample>,
        build_view: impl Fn(HoverAnchor, &TabProcessSample, Option<f32>) -> Option<TabHoverCardView>,
    ) -> bool {
        let Some(due) = self.deadline() else {
            return false;
        };
        if due > now {
            return false;
        }
        let phase = std::mem::take(&mut self.phase);
        match phase {
            Phase::Pending {
                target,
                baseline,
                sampled_at,
                ..
            } => {
                if !is_valid(target) {
                    return false;
                }
                let Some(fresh) = sampler(target.tab_id()) else {
                    return false;
                };
                let cpu_percent = match (baseline.tree, fresh.tree) {
                    (Some(prev), Some(curr)) => compute_cpu_percent(
                        prev.cpu_ns,
                        curr.cpu_ns,
                        now.saturating_duration_since(sampled_at),
                    ),
                    _ => None,
                };
                let view = build_view(target, &fresh, cpu_percent);
                if view.is_none() {
                    return false;
                }
                self.phase = Phase::Visible {
                    target,
                    sample: fresh,
                    sampled_at: now,
                    cpu_percent,
                    next_sample_at: now + REFRESH_INTERVAL,
                    last_view: view,
                };
                true
            }
            Phase::Visible {
                target,
                sample,
                sampled_at,
                last_view,
                ..
            } => {
                if !is_valid(target) {
                    return true;
                }
                let Some(fresh) = sampler(target.tab_id()) else {
                    return true;
                };
                let cpu_percent = match (sample.tree, fresh.tree) {
                    (Some(prev), Some(curr)) => compute_cpu_percent(
                        prev.cpu_ns,
                        curr.cpu_ns,
                        now.saturating_duration_since(sampled_at),
                    ),
                    _ => None,
                };
                let new_view = build_view(target, &fresh, cpu_percent);
                let Some(view) = new_view else {
                    return true;
                };
                let changed = last_view.as_ref() != Some(&view);
                self.phase = Phase::Visible {
                    target,
                    sample: fresh,
                    sampled_at: now,
                    cpu_percent,
                    next_sample_at: now + REFRESH_INTERVAL,
                    last_view: Some(view),
                };
                changed
            }
            Phase::Hidden | Phase::Cooling { .. } => false,
        }
    }

    /// Dismiss any pending, visible, or cooling hover card. When
    /// `suppress_current` is `true`, keeps the currently hovered tab suppressed
    /// until the pointer moves away. Returns `true` if a visible card was hidden.
    pub(crate) fn dismiss(&mut self, suppress_current: bool) -> bool {
        if suppress_current {
            if let Some(target) = self.active_target() {
                self.suppressed = Some(target);
            }
        } else {
            self.suppressed = None;
        }
        let was_visible = matches!(self.phase, Phase::Visible { .. });
        self.phase = Phase::Hidden;
        was_visible
    }

    /// Drop stale state if the hovered tab vanished or switched foreground/parked
    /// status. Returns `true` if a visible card was hidden.
    pub(crate) fn reconcile(&mut self, is_valid: impl Fn(HoverAnchor) -> bool) -> bool {
        if self.suppressed.is_some_and(|t| !is_valid(t)) {
            self.suppressed = None;
        }
        if self.active_target().is_some_and(|t| !is_valid(t)) {
            let was_visible = matches!(self.phase, Phase::Visible { .. });
            self.phase = Phase::Hidden;
            return was_visible;
        }
        false
    }

    /// Build the per-frame view when a card is currently visible.
    pub(crate) fn visible_card(
        &self,
        build_view: impl Fn(HoverAnchor, &TabProcessSample, Option<f32>) -> Option<TabHoverCardView>,
    ) -> Option<TabHoverCardView> {
        let Phase::Visible {
            target,
            sample,
            cpu_percent,
            ..
        } = &self.phase
        else {
            return None;
        };
        build_view(*target, sample, *cpu_percent)
    }
}

impl App {
    /// True when the hover tooltip feature is enabled and no modal/conflicting
    /// interaction blocks it.
    fn tab_hover_allowed(&self) -> bool {
        self.config.tabbar.hover_tooltip
            && !self.settings.open
            && !self.logs.open
            && self.whatsnew.is_none()
            && self.confirm_close.is_none()
            && self.tab_menu.is_none()
            && !self.tab_drag.captures_pointer()
            && !self.visuals_suspended()
            && super::tab::bar_height_points(self.tabs.len(), &self.config.tabbar) > 0.0
    }

    /// Whether `anchor` still names a live tab on the matching surface.
    fn tab_hover_anchor_valid(&self, anchor: HoverAnchor) -> bool {
        if !self.tab_hover_allowed() {
            return false;
        }
        let foreground = self.foreground_count();
        match anchor {
            HoverAnchor::Strip(id) => {
                !self.bg_popover_open && self.tab_index(id).is_some_and(|i| i < foreground)
            }
            HoverAnchor::Popover(id) => {
                self.bg_popover_open && self.tab_index(id).is_some_and(|i| i >= foreground)
            }
        }
    }

    /// Hovered tab anchor under physical cursor position `pos`.
    fn hovered_tab_anchor(&self, pos: Option<(f32, f32)>) -> Option<HoverAnchor> {
        if !self.tab_hover_allowed() {
            return None;
        }
        let (x, y) = pos?;
        let renderer = self.renderer.as_ref()?;
        if self.bg_popover_open {
            if renderer.over_tab_popover(x, y) {
                return renderer.popover_tab_at(x, y).map(HoverAnchor::Popover);
            }
            return None;
        }
        if renderer.over_tab_bar(y, self.tabs.len())
            && let StripTarget::Tab(id) = renderer.tab_strip_target(x, y)
        {
            return Some(HoverAnchor::Strip(id));
        }
        None
    }

    /// Sample live process facts for `tab_id` (off paint).
    fn sample_tab_process(&self, tab_id: u64) -> Option<TabProcessSample> {
        let index = self.tab_index(tab_id)?;
        let tab = &self.tabs[index];
        let shell_pid = tab.pty.shell_pid();
        let fg_pgid = tab.pty.foreground_pgid();
        let running = if shell_pid.is_some() || fg_pgid.is_some() {
            super::tab::job_is_running(fg_pgid, shell_pid)
        } else {
            tab.running
        };
        let target_pid = fg_pgid.or(shell_pid);
        let command = target_pid
            .and_then(|pid| procinfo::command_line(pid).or_else(|| procinfo::command(pid)))
            .or_else(|| tab.cached_command().map(str::to_string));
        let tree = procinfo::process_tree_stats(shell_pid, fg_pgid);
        Some(TabProcessSample {
            command,
            running,
            tree,
        })
    }

    fn build_hover_card_view(
        &self,
        anchor: HoverAnchor,
        sample: &TabProcessSample,
        cpu_percent: Option<f32>,
    ) -> Option<TabHoverCardView> {
        let index = self.tab_index(anchor.tab_id())?;
        let tab = &self.tabs[index];
        let title = truncate_card_text(
            &self.full_title_for_tab(index, tab),
            HOVER_CARD_MAX_TITLE_CHARS,
        );
        let command = sample
            .command
            .as_deref()
            .map(|cmd| truncate_card_text(cmd, HOVER_CARD_MAX_CMD_CHARS));
        let (ram_text, process_count, truncated) = match sample.tree {
            Some(tree) => (
                Some(format_memory_bytes(tree.ram_bytes)),
                tree.process_count,
                tree.truncated,
            ),
            None => (None, 0, false),
        };
        let cpu_text = cpu_percent.map(format_cpu_percent);
        Some(TabHoverCardView {
            anchor,
            title,
            command,
            running: sample.running,
            attention: tab.background && tab.bg_attention,
            cpu_text,
            ram_text,
            process_count,
            truncated,
        })
    }

    /// Advance hover tracking from pointer motion/leave. Returns `true` when
    /// a redraw is required specifically for the hover card.
    pub(crate) fn sync_tab_hover(&mut self, pos: Option<(f32, f32)>) -> bool {
        let target = self.hovered_tab_anchor(pos);
        let now = Instant::now();
        // Sample outside `&mut self.tab_hover` borrow by taking the target first.
        let mut hover = std::mem::take(&mut self.tab_hover);
        let repaint = hover.on_hover(target, now, |id| self.sample_tab_process(id));
        self.tab_hover = hover;
        repaint
    }

    /// Service due hover-delay / 1 Hz refresh deadlines from `about_to_wait`.
    pub(crate) fn service_tab_hover(&mut self, now: Instant) {
        if !self.tab_hover_allowed() {
            if self.tab_hover.dismiss(false)
                && let Some(w) = self.window.as_ref()
            {
                w.request_redraw();
            }
            return;
        }
        let mut hover = std::mem::take(&mut self.tab_hover);
        let repaint = hover.tick(
            now,
            |anchor| self.tab_hover_anchor_valid(anchor),
            |id| self.sample_tab_process(id),
            |anchor, sample, cpu| self.build_hover_card_view(anchor, sample, cpu),
        );
        self.tab_hover = hover;
        if repaint && let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
    }

    /// Dismiss the hover card and request a redraw if it was visible.
    pub(crate) fn dismiss_tab_hover(&mut self, suppress_current: bool) {
        if self.tab_hover.dismiss(suppress_current)
            && let Some(w) = self.window.as_ref()
        {
            w.request_redraw();
        }
    }

    /// Drop stale hover state after tab list mutations.
    pub(crate) fn reconcile_tab_hover(&mut self) {
        let mut hover = std::mem::take(&mut self.tab_hover);
        let repaint = hover.reconcile(|anchor| self.tab_hover_anchor_valid(anchor));
        self.tab_hover = hover;
        if repaint && let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
    }

    /// Syscall-free per-frame snapshot for `renderer::tabbar_ui`.
    pub(crate) fn tab_hover_card_view(&self) -> Option<TabHoverCardView> {
        if !self.tab_hover_allowed() {
            return None;
        }
        self.tab_hover.visible_card(|anchor, sample, cpu| {
            self.tab_hover_anchor_valid(anchor)
                .then(|| self.build_hover_card_view(anchor, sample, cpu))
                .flatten()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(
        cmd: &str,
        running: bool,
        cpu_ns: u64,
        ram_bytes: u64,
        procs: usize,
    ) -> TabProcessSample {
        TabProcessSample {
            command: Some(cmd.to_string()),
            running,
            tree: Some(ProcessTreeSample {
                cpu_ns,
                ram_bytes,
                process_count: procs,
                truncated: false,
            }),
        }
    }

    fn build_view(
        anchor: HoverAnchor,
        s: &TabProcessSample,
        cpu: Option<f32>,
    ) -> Option<TabHoverCardView> {
        let (ram_text, process_count, truncated) = match s.tree {
            Some(tree) => (
                Some(format_memory_bytes(tree.ram_bytes)),
                tree.process_count,
                tree.truncated,
            ),
            None => (None, 0, false),
        };
        Some(TabHoverCardView {
            anchor,
            title: format!("Full Title {}", anchor.tab_id()),
            command: s.command.clone(),
            running: s.running,
            attention: false,
            cpu_text: cpu.map(format_cpu_percent),
            ram_text,
            process_count,
            truncated,
        })
    }

    #[test]
    fn initial_hover_samples_baseline_waits_delay_and_computes_cpu_before_first_paint() {
        let t0 = Instant::now();
        let mut state = TabHoverState::default();
        assert_eq!(state.deadline(), None);

        // Entering tab 10 takes sample #1 immediately, schedules HOVER_DELAY, paints nothing yet.
        let mut calls = 0;
        let repaint = state.on_hover(Some(HoverAnchor::Strip(10)), t0, |_| {
            calls += 1;
            Some(sample("cargo build", true, 1_000_000_000, 120_000_000, 4))
        });
        assert!(!repaint);
        assert_eq!(calls, 1);
        assert_eq!(state.deadline(), Some(t0 + HOVER_DELAY));
        assert!(state.visible_card(build_view).is_none());

        // Intra-tab motion is a zero-syscall, zero-repaint no-op.
        assert!(!state.on_hover(
            Some(HoverAnchor::Strip(10)),
            t0 + Duration::from_millis(100),
            |_| {
                calls += 1;
                None
            }
        ));
        assert_eq!(calls, 1);

        // Before HOVER_DELAY, tick does nothing.
        assert!(!state.tick(
            t0 + HOVER_DELAY - Duration::from_millis(1),
            |_| true,
            |_| {
                calls += 1;
                None
            },
            build_view
        ));
        assert_eq!(calls, 1);

        // At HOVER_DELAY (400 ms), +200 ms CPU time = 50.0% CPU ready on first frame!
        let t1 = t0 + HOVER_DELAY;
        let repaint = state.tick(
            t1,
            |_| true,
            |_| {
                calls += 1;
                Some(sample("cargo build", true, 1_200_000_000, 145_000_000, 5))
            },
            build_view,
        );
        assert!(repaint);
        assert_eq!(calls, 2);
        let card = state.visible_card(build_view).expect("card visible");
        assert_eq!(card.cpu_text.as_deref(), Some("50.0%"));
        assert_eq!(card.ram_text.as_deref(), Some("145 MB"));
        assert_eq!(card.process_count, 5);
        assert_eq!(state.deadline(), Some(t1 + REFRESH_INTERVAL));
    }

    #[test]
    fn leaving_before_delay_cancels_with_zero_frames_and_zero_idle_timers() {
        let t0 = Instant::now();
        let mut state = TabHoverState::default();
        assert!(!state.on_hover(Some(HoverAnchor::Strip(1)), t0, |_| {
            Some(sample("zsh", false, 0, 5_000_000, 1))
        }));
        assert!(state.deadline().is_some());
        assert!(!state.on_hover(None, t0 + Duration::from_millis(100), |_| None));
        assert_eq!(state.deadline(), None);
        assert!(state.visible_card(build_view).is_none());
    }

    #[test]
    fn live_refresh_skips_redraw_when_idle_tab_display_is_unchanged() {
        let t0 = Instant::now();
        let mut state = TabHoverState::default();
        state.on_hover(Some(HoverAnchor::Strip(1)), t0, |_| {
            Some(sample("zsh", false, 50_000_000, 4_200_000, 1))
        });
        let t1 = t0 + HOVER_DELAY;
        assert!(state.tick(
            t1,
            |_| true,
            |_| Some(sample("zsh", false, 50_000_000, 4_200_000, 1)),
            build_view
        ));
        // 1 s later, still 0.0% and 4.2 MB -> no redraw requested!
        let t2 = t1 + REFRESH_INTERVAL;
        assert!(!state.tick(
            t2,
            |_| true,
            |_| Some(sample("zsh", false, 50_000_000, 4_200_000, 1)),
            build_view
        ));
        assert_eq!(state.deadline(), Some(t2 + REFRESH_INTERVAL));
        // When CPU/RAM actually moves, redraw IS requested.
        let t3 = t2 + REFRESH_INTERVAL;
        assert!(state.tick(
            t3,
            |_| true,
            |_| Some(sample("zsh", false, 175_000_000, 6_400_000, 1)),
            build_view
        ));
        let card = state.visible_card(build_view).unwrap();
        assert_eq!(card.cpu_text.as_deref(), Some("12.5%"));
        assert_eq!(card.ram_text.as_deref(), Some("6.4 MB"));
    }

    #[test]
    fn gliding_across_controls_into_adjacent_tab_switches_immediately_within_grace() {
        let t0 = Instant::now();
        let mut state = TabHoverState::default();
        state.on_hover(Some(HoverAnchor::Strip(1)), t0, |_| {
            Some(sample("zsh", false, 0, 4_000_000, 1))
        });
        let t1 = t0 + HOVER_DELAY;
        assert!(state.tick(
            t1,
            |_| true,
            |_| Some(sample("zsh", false, 0, 4_000_000, 1)),
            build_view
        ));
        // Pointer crosses Close/Park between tab 1 and tab 2 -> hides card, NO timer!
        let t2 = t1 + Duration::from_millis(50);
        assert!(state.on_hover(None, t2, |_| None));
        assert_eq!(state.deadline(), None);
        assert!(state.visible_card(build_view).is_none());

        // Lands on tab 2 within GLIDE_GRACE -> opens immediately with RAM/command,
        // warming up CPU for INITIAL_CPU_DELAY.
        let t3 = t2 + Duration::from_millis(120);
        assert!(state.on_hover(Some(HoverAnchor::Strip(2)), t3, |_| {
            Some(sample("nvim main.rs", true, 500_000_000, 48_000_000, 2))
        }));
        let card = state
            .visible_card(build_view)
            .expect("immediate glide card");
        assert_eq!(card.anchor, HoverAnchor::Strip(2));
        assert_eq!(card.command.as_deref(), Some("nvim main.rs"));
        assert_eq!(card.ram_text.as_deref(), Some("48.0 MB"));
        assert_eq!(card.cpu_text, None);
        assert_eq!(state.deadline(), Some(t3 + INITIAL_CPU_DELAY));

        // After INITIAL_CPU_DELAY, CPU fills in and cadence moves to REFRESH_INTERVAL.
        let t4 = t3 + INITIAL_CPU_DELAY;
        assert!(state.tick(
            t4,
            |_| true,
            |_| Some(sample("nvim main.rs", true, 525_000_000, 48_000_000, 2)),
            build_view
        ));
        let card = state.visible_card(build_view).unwrap();
        assert_eq!(card.cpu_text.as_deref(), Some("10.0%"));
        assert_eq!(state.deadline(), Some(t4 + REFRESH_INTERVAL));
    }

    #[test]
    fn dismiss_with_suppression_prevents_repop_until_pointer_leaves_tab() {
        let t0 = Instant::now();
        let mut state = TabHoverState::default();
        state.on_hover(Some(HoverAnchor::Popover(7)), t0, |_| {
            Some(sample("node dev.js", true, 0, 90_000_000, 3))
        });
        let t1 = t0 + HOVER_DELAY;
        assert!(state.tick(
            t1,
            |_| true,
            |_| Some(sample("node dev.js", true, 0, 90_000_000, 3)),
            build_view
        ));
        assert!(state.dismiss(true));
        assert_eq!(state.deadline(), None);
        // Twitching over the same row stays suppressed.
        assert!(!state.on_hover(
            Some(HoverAnchor::Popover(7)),
            t1 + Duration::from_millis(10),
            |_| panic!("suppressed tab must not sample")
        ));
        assert_eq!(state.deadline(), None);
        // Moving to another row clears suppression and starts normal pending delay
        // (dismiss also cleared Cooling, so no glide after a click).
        assert!(!state.on_hover(
            Some(HoverAnchor::Popover(8)),
            t1 + Duration::from_millis(20),
            |_| Some(sample("python3", true, 0, 30_000_000, 1))
        ));
        assert_eq!(
            state.deadline(),
            Some(t1 + Duration::from_millis(20) + HOVER_DELAY)
        );
    }

    #[test]
    fn reconcile_clears_vanished_tab_and_stops_timers() {
        let t0 = Instant::now();
        let mut state = TabHoverState::default();
        state.on_hover(Some(HoverAnchor::Strip(5)), t0, |_| {
            Some(sample("zsh", false, 0, 4_000_000, 1))
        });
        assert!(state.tick(
            t0 + HOVER_DELAY,
            |_| true,
            |_| Some(sample("zsh", false, 0, 4_000_000, 1)),
            build_view
        ));
        assert!(state.reconcile(|anchor| anchor != HoverAnchor::Strip(5)));
        assert_eq!(state.deadline(), None);
        assert!(state.visible_card(build_view).is_none());
    }

    fn test_app() -> App {
        let mut config = crate::config::Config::default();
        config.tabbar.max_label_chars = 16;
        let mut app = App::new(
            None,
            crate::theme::Theme::default(),
            config,
            crate::app::AppStartup {
                config_path_override: None,
                cli_theme: None,
                config_corrupt: false,
            },
            std::sync::Arc::new(std::sync::Mutex::new(crate::logbuf::LogBuffer::new(10))),
        );
        for id in [10, 20] {
            let (pty, _, _) = crate::pty::test_support::session();
            let terminal = crate::term::Terminal::new(20, 2, crate::theme::Theme::default());
            app.tabs.push(crate::app::Tab::new(id, terminal, pty));
        }
        app
    }

    #[test]
    fn app_hover_card_uses_full_untruncated_title_and_respects_config_and_surface() {
        let mut app = test_app();
        // Give tab 10 a long live OSC title that gets truncated in the strip.
        app.tabs[0].running = true;
        app.tabs[0]
            .terminal
            .feed(b"\x1b]2;a-very-long-running-session-title-that-overflows\x07");
        let strip_title = app.title_for_tab(0, &app.tabs[0]);
        let full_title = app.full_title_for_tab(0, &app.tabs[0]);
        assert!(strip_title.chars().count() <= 16);
        assert_eq!(
            full_title,
            "a-very-long-running-session-title-that-overflows"
        );

        // Drive hover card to Visible on foreground tab 10.
        let t0 = Instant::now();
        app.tab_hover
            .on_hover(Some(HoverAnchor::Strip(10)), t0, |_| {
                Some(sample("opencode --session main", true, 0, 64_000_000, 3))
            });
        app.service_tab_hover(t0 + HOVER_DELAY);
        let card = app.tab_hover_card_view().expect("strip hover card visible");
        assert_eq!(card.title, full_title);
        assert_eq!(card.anchor, HoverAnchor::Strip(10));

        // Opening Settings or disabling hover_tooltip hides the card.
        app.settings.open = true;
        assert!(app.tab_hover_card_view().is_none());
        app.settings.open = false;
        assert!(app.tab_hover_card_view().is_some());

        app.config.tabbar.hover_tooltip = false;
        assert!(app.tab_hover_card_view().is_none());
        app.config.tabbar.hover_tooltip = true;

        // Keyboard input dismisses and suppresses re-hover on tab 10.
        app.note_input();
        assert!(app.tab_hover_card_view().is_none());
        assert_eq!(app.tab_hover.deadline(), None);

        // Background popover anchor is valid only for parked tabs while popover is open.
        app.tabs[1].background = true;
        assert!(!app.tab_hover_anchor_valid(HoverAnchor::Popover(20)));
        app.bg_popover_open = true;
        assert!(app.tab_hover_anchor_valid(HoverAnchor::Popover(20)));
        assert!(!app.tab_hover_anchor_valid(HoverAnchor::Strip(10)));
        assert!(!app.tab_hover_anchor_valid(HoverAnchor::Popover(10)));
    }
}
