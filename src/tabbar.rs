//! Tab-strip layout math (Ghostty style).
//!
//! Pure, toolkit-free geometry so it stays unit-testable: the egui overlay
//! only paints what these helpers return. All values are logical points.
//! Dimensions come from [`crate::config::TabbarConfig`] and the fixed control
//! metrics below.
//!
//! Layout: an inset pill container holds equal-width tabs splitting the
//! available width (50% each for 2, 33% each for 3, …) down to
//! `min_tab_width`, then scrolling. On macOS the container starts
//! right of the traffic lights (see [`leading_inset_points`]). The active
//! tab is a nested pill. The close `×` is reserved on the **left** of each
//! tab, followed immediately by park `↓` (both painted on hover only,
//! layout-stable). The `⌘N` shortcut hint sits on the right for the first 9
//! tabs when enough title space remains. A lone tab keeps the container
//! outline and a left-hand park button (inset by `SINGLE_TAB_PARK_LEAD`),
//! without a close box or shortcut.
//! When parked tabs exist, a count pill after `+` reserves its width from
//! the container and opens the background-tab popover.

use std::time::{Duration, Instant};

use crate::config::TabbarConfig;
use crate::progstatus::StatusSummary;

/// A painted tab's identity is independent of its position (and label).
#[derive(Default)]
pub struct TabLabel {
    pub id: u64,
    pub title: String,
    /// `OSC 7501` record counts for the status badge.
    pub status: StatusSummary,
    /// Start of the attention glow while the tab is unseen.
    pub glow: Option<Instant>,
}

/// One row of the background-tab tray popover.
#[derive(Default)]
pub struct BackgroundTabLabel {
    pub id: u64,
    pub title: String,
    /// A foreground job (not the shell prompt) owns the terminal.
    pub running: bool,
    /// The job finished while the tab was backgrounded and unseen.
    pub attention: bool,
    /// `OSC 7501` record counts for the status badge.
    pub status: StatusSummary,
    /// Start of the attention glow while the tab is unseen.
    pub glow: Option<Instant>,
}

/// One status-badge item: a coloured dot and a record count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeKind {
    Blocked,
    Working,
    Error,
    Done,
    Idle,
}

/// Non-empty badge items in display (and keep-on-narrow-tabs) order:
/// waiting on the user first, idle last.
pub fn badges(status: &StatusSummary) -> impl Iterator<Item = (BadgeKind, usize)> {
    [
        (BadgeKind::Blocked, status.blocked),
        (BadgeKind::Working, status.working),
        (BadgeKind::Error, status.error),
        (BadgeKind::Done, status.done),
        (BadgeKind::Idle, status.idle),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
}

/// Width (and height) of a painted state icon.
pub const BADGE_ICON: f32 = 10.0;
/// Between an icon and its count.
pub const BADGE_ICON_GAP: f32 = 3.0;
/// Between items, and between the title and the first item.
pub const BADGE_ITEM_GAP: f32 = 6.0;
/// Title width kept before any badge item is shown.
pub const BADGE_MIN_TITLE: f32 = 32.0;

/// Place a fitted title (`title_w` wide) and its badge (`badge_w`, as
/// returned by [`fit_badges`], including the gap before it) as one group
/// centred in the title region, so the badge sits right after the text.
/// Returns the title's left edge and the first badge item's left edge.
/// Without a badge the title is centred exactly as before.
pub fn title_badge_layout(
    region_left: f32,
    region_w: f32,
    title_w: f32,
    badge_w: f32,
) -> (f32, f32) {
    let group = (title_w + badge_w).min(region_w.max(0.0));
    let title_x = region_left + ((region_w - group) * 0.5).max(0.0);
    (title_x, title_x + title_w + BADGE_ITEM_GAP)
}

/// How many leading badge items (with count texts `text_widths` wide) fit
/// beside a title area of `title_w`, and the width they take including the
/// gap before them. Items drop from the end; the title keeps at least
/// [`BADGE_MIN_TITLE`] so it never loses even its ellipsis to a badge.
pub fn fit_badges(text_widths: &[f32], title_w: f32) -> (usize, f32) {
    let budget = title_w - BADGE_MIN_TITLE;
    let mut used = 0.0;
    let mut kept = 0;
    for w in text_widths {
        let next = used + BADGE_ITEM_GAP + BADGE_ICON + BADGE_ICON_GAP + w;
        if next > budget {
            break;
        }
        used = next;
        kept += 1;
    }
    (kept, used)
}

/// `[tabbar] attention`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttentionMode {
    Pulse,
    Static,
    Off,
}

impl AttentionMode {
    pub fn from_config(value: &str) -> Self {
        match value {
            "static" => Self::Static,
            "off" => Self::Off,
            _ => Self::Pulse,
        }
    }
}

/// Length of the attention pulse before it settles into a steady glow.
pub const GLOW_PULSE: Duration = Duration::from_millis(1500);
/// A tab already glowing pulses again only after this long, so a program
/// ringing the bell every few seconds cannot keep frames running.
pub const GLOW_REPULSE: Duration = Duration::from_secs(10);
/// Settled glow intensity; the pulse breathes between this and 1.
pub const GLOW_STEADY: f32 = 0.6;
const GLOW_BREATHS: f32 = 2.0;
const GLOW_FRAME: Duration = Duration::from_millis(16);

/// Glow intensity (0–1) for a pulse started at `started`, and when the
/// next frame is needed: `MAX` once settled (or for a static glow), so a
/// glowing tab costs no frames after the pulse. Driven by wall-clock time,
/// so late or skipped frames catch up rather than stretch the animation.
pub fn glow(started: Instant, now: Instant, mode: AttentionMode) -> (f32, Duration) {
    match mode {
        AttentionMode::Off => (0.0, Duration::MAX),
        AttentionMode::Static => (GLOW_STEADY, Duration::MAX),
        AttentionMode::Pulse => {
            let elapsed = now.saturating_duration_since(started);
            if elapsed >= GLOW_PULSE {
                return (GLOW_STEADY, Duration::MAX);
            }
            let t = elapsed.as_secs_f32() / GLOW_PULSE.as_secs_f32();
            // Starts and ends at the steady level, so settling never jumps.
            let breath = 0.5 - 0.5 * (std::f32::consts::TAU * GLOW_BREATHS * t).cos();
            (
                GLOW_STEADY + (1.0 - GLOW_STEADY) * breath,
                GLOW_FRAME.min(GLOW_PULSE - elapsed),
            )
        }
    }
}

/// Move an existing tab to this final, zero-based position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabMove {
    pub id: u64,
    pub to: usize,
}

/// Open state of a tab's right-click context menu. Holds the target tab's
/// stable identity (never a positional index) and click position in logical
/// points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabContextMenu {
    pub tab_id: u64,
    pub pos: [f32; 2],
}

/// Action chosen from a tab's right-click context menu, carrying the target
/// tab's stable identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabContextAction {
    Duplicate(u64),
    /// Split the tab's focused pane, new pane on the right.
    SplitRight(u64),
    /// Split the tab's focused pane, new pane below.
    SplitDown(u64),
    Park(u64),
    MoveLeft(u64),
    MoveRight(u64),
    CopyPath(u64),
    Close(u64),
    CloseOthers(u64),
    CloseToRight(u64),
}

/// Per-frame snapshot for rendering an open tab context menu. All
/// enabled/disabled flags are computed from the live tab list so the widget
/// remains stateless.
#[derive(Clone, Debug, PartialEq)]
pub struct TabContextMenuView {
    pub tab_id: u64,
    pub pos: [f32; 2],
    pub can_move_left: bool,
    pub can_move_right: bool,
    pub has_path: bool,
    /// Whether the tab's focused pane has room for a split to the right /
    /// below (pane cap, minimum pane size).
    pub can_split_right: bool,
    pub can_split_down: bool,
    pub can_close_others: bool,
    pub can_close_right: bool,
    pub park_shortcut: Option<String>,
}

/// Nominal width (logical points) of the tab right-click context menu.
pub const CONTEXT_MENU_WIDTH: f32 = 228.0;
/// Side (logical points) of a pane glyph in the tab context menu.
pub const CONTEXT_MENU_ICON_SIZE: f32 = 14.0;
/// Left gutter (logical points) every context menu label reserves for glyphs.
pub const CONTEXT_MENU_ICON_GUTTER: f32 = 22.0;
/// Margin (logical points) kept between the tab context menu and window edges.
pub const CONTEXT_MENU_MARGIN: f32 = 6.0;
/// Row height (logical points) for each context menu item.
pub const CONTEXT_MENU_ROW_HEIGHT: f32 = 26.0;
/// Separator height (logical points) between context menu groups.
pub const CONTEXT_MENU_SEP_HEIGHT: f32 = 9.0;

/// Which UI surface owns a hovered tab: a foreground strip cell or a parked
/// row inside the background-tab tray popover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoverAnchor {
    Strip(u64),
    Popover(u64),
}

impl HoverAnchor {
    pub fn tab_id(self) -> u64 {
        match self {
            Self::Strip(id) | Self::Popover(id) => id,
        }
    }
}

/// Per-frame snapshot for rendering the Chrome-style tab hover tooltip.
/// `PartialEq` lets live 1 Hz refreshes skip redraws when displayed text did
/// not change (e.g. an idle shell sitting at `0.0%`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabHoverCardView {
    pub anchor: HoverAnchor,
    /// Full untruncated tab title (capped for vertical card bounds).
    pub title: String,
    /// Full foreground command line (or fallback executable basename).
    pub command: Option<String>,
    /// True when a foreground job (not the shell prompt) owns the terminal.
    pub running: bool,
    /// True when a parked tab finished a job while unseen.
    pub attention: bool,
    /// Formatted CPU percentage (`"0.0%"`, `"14.2%"`, `"340%"`), or `None`
    /// while warming up on an immediate glide or on unsupported platforms.
    pub cpu_text: Option<String>,
    /// Formatted decimal RAM (`"840 KB"`, `"42.5 MB"`, `"1.42 GB"`), or `None`
    /// on unsupported platforms.
    pub ram_text: Option<String>,
    /// Number of live processes summed into the CPU/RAM reading.
    pub process_count: usize,
    /// True when the process-tree walk hit `procinfo::MAX_TREE_PIDS`.
    pub truncated: bool,
}

/// Nominal width (logical points) of the tab hover card.
pub const HOVER_CARD_WIDTH: f32 = 280.0;
/// Margin (logical points) kept between the tab hover card and window edges.
pub const HOVER_CARD_MARGIN: f32 = 6.0;
/// Vertical gap (logical points) below the tab strip.
pub const HOVER_CARD_GAP: f32 = 4.0;
/// Gap (logical points) between the background-tab popover and its hover card.
pub const HOVER_CARD_POPOVER_GAP: f32 = 6.0;
/// Max characters kept in the hover card's title line.
pub const HOVER_CARD_MAX_TITLE_CHARS: usize = 200;
/// Max characters kept in the hover card's running-command line.
pub const HOVER_CARD_MAX_CMD_CHARS: usize = 160;

fn clamp_card_axis(pos: f32, limit: f32, size: f32, min_margin: f32) -> f32 {
    if !pos.is_finite() || !limit.is_finite() || !size.is_finite() || !min_margin.is_finite() {
        return HOVER_CARD_MARGIN;
    }
    let max = (limit - size - HOVER_CARD_MARGIN).max(min_margin);
    pos.clamp(min_margin, max)
}

/// Anchor a strip tab's hover card horizontally centered beneath its visible
/// rect, clamped inside a window of `screen` logical points.
pub fn hover_card_pos(
    tab_rect: [f32; 4],
    bar_h: f32,
    screen: [f32; 2],
    card: [f32; 2],
) -> [f32; 2] {
    let centered_x = (tab_rect[0] + tab_rect[2] - card[0]) * 0.5;
    [
        clamp_card_axis(centered_x, screen[0], card[0], HOVER_CARD_MARGIN),
        clamp_card_axis(
            bar_h + HOVER_CARD_GAP,
            screen[1],
            card[1],
            HOVER_CARD_MARGIN,
        ),
    ]
}

/// Anchor a background-popover row's hover card to the left of the popover,
/// vertically aligned with the hovered row so gliding down the list never
/// obscures sibling rows. In narrow windows where there is not enough room on
/// the left, fall back below the popover.
pub fn popover_hover_card_pos(
    popover: [f32; 4],
    row: [f32; 4],
    bar_h: f32,
    screen: [f32; 2],
    card: [f32; 2],
) -> [f32; 2] {
    let left_x = popover[0] - card[0] - HOVER_CARD_POPOVER_GAP;
    let min_y = if bar_h.is_finite() {
        (bar_h + HOVER_CARD_GAP).max(HOVER_CARD_MARGIN)
    } else {
        HOVER_CARD_MARGIN
    };
    if left_x.is_finite() && left_x >= HOVER_CARD_MARGIN {
        [
            clamp_card_axis(left_x, screen[0], card[0], HOVER_CARD_MARGIN),
            clamp_card_axis(row[1], screen[1], card[1], min_y),
        ]
    } else {
        // Narrow window: place beneath the popover, right-aligned with it.
        let x = popover[2] - card[0];
        let y = popover[3] + HOVER_CARD_POPOVER_GAP;
        [
            clamp_card_axis(x, screen[0], card[0], HOVER_CARD_MARGIN),
            clamp_card_axis(y, screen[1], card[1], HOVER_CARD_MARGIN),
        ]
    }
}

/// Compute per-core CPU percentage (`100%` = 1 full core) from two cumulative
/// CPU-nanosecond readings separated by `elapsed` wall time.
pub fn compute_cpu_percent(prev_cpu_ns: u64, next_cpu_ns: u64, elapsed: Duration) -> Option<f32> {
    let wall_ns = elapsed.as_nanos();
    if wall_ns == 0 {
        return None;
    }
    let delta_ns = next_cpu_ns.saturating_sub(prev_cpu_ns) as f64;
    let pct = (delta_ns / wall_ns as f64) * 100.0;
    pct.is_finite().then_some(pct.max(0.0) as f32)
}

/// Format CPU percentage cleanly (`"0.0%"`, `"14.2%"`, `"100%"`, `"340%"`).
pub fn format_cpu_percent(percent: f32) -> String {
    let pct = if percent.is_finite() && percent > 0.0 {
        percent
    } else {
        0.0
    };
    if pct >= 99.95 {
        format!("{pct:.0}%")
    } else {
        format!("{pct:.1}%")
    }
}

/// Format memory usage in decimal SI units matching Chrome and macOS Activity
/// Monitor (`1 KB = 1,000 B`, `1 MB = 1,000,000 B`, `1 GB = 1,000,000,000 B`).
pub fn format_memory_bytes(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    if bytes < 1_000 {
        format!("{bytes} B")
    } else if bytes < 999_500 {
        format!("{:.0} KB", bytes as f64 / KB)
    } else if bytes < 99_950_000 {
        format!("{:.1} MB", bytes as f64 / MB)
    } else if bytes < 999_500_000 {
        format!("{:.0} MB", bytes as f64 / MB)
    } else if bytes < 99_950_000_000 {
        format!("{:.2} GB", bytes as f64 / GB)
    } else {
        format!("{:.1} GB", bytes as f64 / GB)
    }
}

/// Ellipsis-truncate text for hover card labels on a Unicode scalar boundary.
pub fn truncate_card_text(text: &str, max_chars: usize) -> String {
    let max_chars = max_chars.max(1);
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut kept: String = text.chars().take(max_chars - 1).collect();
    while kept.ends_with(' ') {
        kept.pop();
    }
    kept.push('…');
    kept
}

/// Clamp a context menu's top-left corner inside a window of `screen` points
/// so right-clicks near the right or bottom edge stay visible on the first
/// frame.
pub fn context_menu_pos(click: [f32; 2], screen: [f32; 2], menu: [f32; 2]) -> [f32; 2] {
    let clamp_axis = |pos: f32, limit: f32, size: f32| -> f32 {
        if !pos.is_finite() || !limit.is_finite() || !size.is_finite() {
            return CONTEXT_MENU_MARGIN;
        }
        let max = (limit - size - CONTEXT_MENU_MARGIN).max(CONTEXT_MENU_MARGIN);
        pos.clamp(CONTEXT_MENU_MARGIN, max)
    };
    [
        clamp_axis(click[0], screen[0], menu[0]),
        clamp_axis(click[1], screen[1], menu[1]),
    ]
}

/// Display label for the configured park/background shortcut, or `None` when
/// disabled or unset.
pub fn park_shortcut_label(input: &crate::config::InputConfig) -> Option<String> {
    let key = input.background_key.trim();
    if key.is_empty() {
        return None;
    }
    let key = key.to_ascii_uppercase();
    if cfg!(target_os = "macos") {
        if input.background_super {
            Some(format!("⌘{key}"))
        } else if input.background_ctrl_shift {
            Some(format!("Ctrl+Shift+{key}"))
        } else {
            None
        }
    } else if input.background_ctrl_shift {
        Some(format!("Ctrl+Shift+{key}"))
    } else if input.background_super {
        Some(format!("Super+{key}"))
    } else {
        None
    }
}

const DRAG_THRESHOLD: f32 = 6.0;
const SCROLL_EDGE: f32 = 24.0;
const SCROLL_SPEED: f32 = 600.0;

#[derive(Clone, Copy, Debug)]
struct TabPress {
    id: u64,
    x: f32,
    grab: f32,
    dragging: bool,
}

/// App-owned pointer gesture. Native events advance it even when presentation
/// is deferred; the widget only projects the preview and returns a drop action.
/// Cancellation retains the matching release, never forwarding it to a PTY.
#[derive(Default)]
pub struct TabDrag {
    press: Option<TabPress>,
    pointer: Option<[f32; 2]>,
    held: bool,
    swallow_release: bool,
    released: bool,
    cancelled: bool,
}

/// Last/current strip geometry, all in logical points. `left` includes the
/// horizontal scroll offset; `viewport` excludes traffic lights and `+`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DragLayout {
    pub viewport: [f32; 4],
    pub left: f32,
    pub width: f32,
    pub count: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct DragPreview {
    pub to: usize,
    pub left: f32,
}

fn contains(rect: [f32; 4], [x, y]: [f32; 2]) -> bool {
    x >= rect[0] && x < rect[2] && y >= rect[1] && y < rect[3]
}

impl TabDrag {
    /// Begin a primary press on the strip. Only a tab body supplies a source;
    /// close/park/plus/empty chrome still own their release, but cannot start a drag.
    pub(crate) fn begin(&mut self, source: Option<(u64, [f32; 4])>, pointer: [f32; 2]) {
        *self = Self {
            press: source.and_then(|(id, rect)| {
                let width = rect[2] - rect[0];
                (width > 0.0 && width.is_finite()).then(|| TabPress {
                    id,
                    x: pointer[0],
                    grab: ((pointer[0] - rect[0]) / width).clamp(0.0, 1.0),
                    dragging: false,
                })
            }),
            pointer: Some(pointer),
            held: true,
            swallow_release: true,
            ..Self::default()
        };
    }

    /// Return the tab to activate exactly once, when horizontal motion crosses
    /// the threshold. A vertical move alone is not a reorder gesture.
    pub(crate) fn moved(&mut self, pointer: [f32; 2]) -> Option<u64> {
        self.pointer = Some(pointer);
        let press = self.press.as_mut()?;
        if self.held && !press.dragging && (pointer[0] - press.x).abs() >= DRAG_THRESHOLD {
            press.dragging = true;
            return Some(press.id);
        }
        None
    }

    pub(crate) fn pointer_gone(&mut self) {
        if self.held {
            self.pointer = None;
        }
    }

    pub(crate) fn captures_pointer(&self) -> bool {
        self.held
    }

    pub(crate) fn source(&self) -> Option<u64> {
        self.press.map(|press| press.id)
    }

    pub(crate) fn dragging(&self) -> bool {
        self.press.is_some_and(|press| press.dragging)
    }

    pub(crate) fn suppress_clicks(&self) -> bool {
        self.cancelled || self.dragging()
    }

    /// The matching release is swallowed even after Escape or focus loss.
    pub(crate) fn release(&mut self) -> bool {
        if !self.swallow_release {
            return false;
        }
        self.swallow_release = false;
        self.held = false;
        self.released = true;
        true
    }

    pub(crate) fn cancel(&mut self) -> bool {
        let changed = self.held || self.press.is_some();
        if changed {
            self.press = None;
            self.cancelled = true;
        }
        changed
    }

    pub(crate) fn focus_lost(&mut self) {
        self.cancel();
        // A release outside this window may never arrive. Stop capturing motion
        // now, but retain the release guard until a release or a fresh press.
        self.held = false;
        self.released = true;
    }

    /// A vanished source must not turn into the tab that took its old slot.
    pub(crate) fn retain_source(&mut self, valid: bool) {
        if self.press.is_some() && !valid {
            self.cancel();
        }
    }

    pub(crate) fn preview(&self, layout: DragLayout) -> Option<DragPreview> {
        let press = self.press.filter(|press| press.dragging)?;
        let pointer = self.pointer?;
        if layout.count < 2 || layout.width <= 0.0 || !layout.width.is_finite() {
            return None;
        }
        if self.released && !contains(layout.viewport, pointer) {
            return None;
        }
        let center = pointer[0] + (0.5 - press.grab) * layout.width;
        if !center.is_finite() {
            return None;
        }
        let to = ((center - layout.left) / layout.width)
            .floor()
            .clamp(0.0, (layout.count - 1) as f32) as usize;
        let left = if self.released {
            layout.left + to as f32 * layout.width
        } else {
            (pointer[0] - press.grab * layout.width).clamp(
                layout.viewport[0],
                (layout.viewport[2] - layout.width).max(layout.viewport[0]),
            )
        };
        Some(DragPreview { to, left })
    }

    pub(crate) fn drop_action(&self, layout: DragLayout, from: usize) -> Option<TabMove> {
        if !self.released {
            return None;
        }
        let preview = self.preview(layout)?;
        (preview.to != from).then_some(TabMove {
            id: self.source()?,
            to: preview.to,
        })
    }

    /// Retire the ended gesture after the widget has suppressed its click and
    /// gathered its drop action. Keep cancellation until the next native press.
    pub(crate) fn finish_frame(&mut self) {
        if self.released {
            self.press = None;
            self.released = false;
        }
    }

    pub(crate) fn scroll_offset(&self, layout: DragLayout, offset: f32, dt: f32) -> f32 {
        let max = (layout.width * layout.count as f32 - (layout.viewport[2] - layout.viewport[0]))
            .max(0.0);
        let offset = offset.clamp(0.0, max);
        if !self.held || !self.dragging() {
            return offset;
        }
        let Some(pointer) = self.pointer.filter(|&pos| contains(layout.viewport, pos)) else {
            return offset;
        };
        let edge = SCROLL_EDGE.min((layout.viewport[2] - layout.viewport[0]) * 0.5);
        if edge <= 0.0 || !dt.is_finite() {
            return offset;
        }
        let left = ((layout.viewport[0] + edge - pointer[0]) / edge).clamp(0.0, 1.0);
        let right = ((pointer[0] - (layout.viewport[2] - edge)) / edge).clamp(0.0, 1.0);
        (offset + (right - left) * SCROLL_SPEED * dt.clamp(0.0, 0.05)).clamp(0.0, max)
    }
}

/// Remap an index after removing `from` and inserting it at final index `to`.
/// Used for both the active tab and the persistent PTY service cursor.
pub(crate) fn index_after_move(index: usize, from: usize, to: usize) -> usize {
    if index == from {
        to
    } else if from < to && index > from && index <= to {
        index - 1
    } else if to < from && index >= to && index < from {
        index + 1
    } else {
        index
    }
}

/// Width reserved on the left of the bar for the OS traffic lights
/// (lights + margin). 64pt on macOS, 0 elsewhere. A single `cfg!`
/// definition so every platform type-checks the same code.
pub const TRAFFIC_LIGHTS_WIDTH_POINTS: f32 = if cfg!(target_os = "macos") { 64.0 } else { 0.0 };

/// Visual inset of the active/hover pill inside its tab cell.
pub const TAB_PILL_INSET_X: f32 = 1.0;
/// Visual inset of the active/hover pill inside its tab cell.
pub const TAB_PILL_INSET_Y: f32 = 2.0;
/// Park-button hit width, immediately after the optional left close box.
pub const TAB_PARK_RESERVE: f32 = 14.0;

/// Leading inset before the tab container: the normal margin plus the
/// traffic-light reserve on macOS.
pub fn leading_inset_points(config: &TabbarConfig) -> f32 {
    config.inset_x + TRAFFIC_LIGHTS_WIDTH_POINTS
}

/// Width available for the tab container given the full window width
/// `screen_w` in points (minus leading/trailing insets, the `+` button
/// and its gap). A non-empty background tray reserves one more gap plus
/// its pill to the right of `+`. Never negative.
pub fn container_width_points(screen_w: f32, background: usize, config: &TabbarConfig) -> f32 {
    let tray = background_tray_width(background, config);
    let tray_reserve = if tray > 0.0 {
        config.plus_gap + tray
    } else {
        0.0
    };
    (screen_w
        - leading_inset_points(config)
        - config.inset_x
        - config.plus_diameter
        - config.plus_gap
        - tray_reserve)
        .max(0.0)
}

/// `+` new-tab button rect `[x, y, w, h]` in bar-local points.
pub fn plus_rect(screen_w: f32, background: usize, config: &TabbarConfig) -> [f32; 4] {
    let leading = leading_inset_points(config);
    let cw = container_width_points(screen_w, background, config);
    [
        leading + cw + config.plus_gap,
        config.inset_y,
        config.plus_diameter,
        config.plus_diameter,
    ]
}

/// Width of the background-tray pill: hidden at zero, otherwise one `+`
/// diameter plus room for the count's extra digit(s).
pub fn background_tray_width(count: usize, config: &TabbarConfig) -> f32 {
    if count == 0 {
        return 0.0;
    }
    let extra = match count {
        0..=9 => 0.0,
        10..=99 => 8.0,
        _ => 16.0,
    };
    config.plus_diameter + extra
}

/// Background-tray pill rect `[x, y, w, h]` in bar-local points, or `None`
/// when no background tab exists.
pub fn tray_rect(screen_w: f32, background: usize, config: &TabbarConfig) -> Option<[f32; 4]> {
    let width = background_tray_width(background, config);
    if width <= 0.0 {
        return None;
    }
    let plus = plus_rect(screen_w, background, config);
    Some([
        plus[0] + plus[2] + config.plus_gap,
        config.inset_y,
        width,
        config.plus_diameter,
    ])
}

/// True when `(x, y)` (bar-local points) is empty draggable chrome: inside
/// the bar but not on the traffic lights, a tab, or the `+` button.
/// Callers on macOS start a native window drag (`Window::drag_window`)
/// in this case so the merged titlebar behaves like Brave's.
pub fn is_titlebar_drag(
    x: f32,
    y: f32,
    screen_w: f32,
    bar_h: f32,
    config: &TabbarConfig,
    painted: StripTarget,
    background: usize,
) -> bool {
    // The last painted controls take precedence over geometric fallback (for
    // example during a resize/config transition). Never reinterpret a tab,
    // close box or plus press as a window drag.
    if painted != StripTarget::Empty {
        return false;
    }
    if bar_h <= 0.0 || y < 0.0 || y >= bar_h {
        return false;
    }
    if x < 0.0 || x >= screen_w {
        return false;
    }
    // OS traffic lights handle their own clicks.
    if x < TRAFFIC_LIGHTS_WIDTH_POINTS {
        return false;
    }
    // Tabs tile the container; only the vertical insets above/below them
    // count as empty when `x` falls inside the container range.
    let leading = leading_inset_points(config);
    let cw = container_width_points(screen_w, background, config);
    let container_h = (bar_h - config.inset_y * 2.0).max(0.0);
    let in_tab_row = y >= config.inset_y && y < config.inset_y + container_h;
    if in_tab_row && x >= leading && x < leading + cw {
        return false;
    }
    let p = plus_rect(screen_w, background, config);
    if x >= p[0] && x < p[0] + p[2] && y >= p[1] && y < p[1] + p[3] {
        return false;
    }
    if let Some(t) = tray_rect(screen_w, background, config)
        && x >= t[0]
        && x < t[0] + t[2]
        && y >= t[1]
        && y < t[1] + t[3]
    {
        return false;
    }
    true
}

/// `⌘1`..`⌘9` for the first nine tabs, `None` afterwards.
pub fn shortcut_label(index: usize) -> Option<String> {
    if index < 9 {
        Some(format!("⌘{}", index + 1))
    } else {
        None
    }
}

/// Equal tab width splitting `available` points: 50% each for 2 tabs,
/// 33% each for 3, and so on down to `config.min_tab_width`.
///
/// Callers scroll horizontally when `tab_width * count > available`
/// (i.e. every tab is at the minimum and still doesn't fit).
pub fn tab_width(available: f32, count: usize, config: &TabbarConfig) -> f32 {
    if count == 0 || !available.is_finite() {
        return config.min_tab_width;
    }
    if available <= 0.0 {
        return config.min_tab_width;
    }
    (available / count as f32).max(config.min_tab_width)
}

/// Margin between a tab's left edge and its close glyph's box. The close hit
/// box includes it, so the × sits `TAB_CLOSE_LEAD` further in without
/// changing the spacing to the park button.
pub const TAB_CLOSE_LEAD: f32 = 4.0;

/// Leading margin before the park button of a lone tab (which has no close
/// box), keeping `↓` clear of the container's rounded outline.
pub const SINGLE_TAB_PARK_LEAD: f32 = 8.0;

/// Close hit box `[x, y, w, h]` for a tab starting at `tab_x` (left side),
/// including the leading margin.
pub fn close_hit(tab_x: f32, bar_h: f32, config: &TabbarConfig) -> [f32; 4] {
    [tab_x, 0.0, TAB_CLOSE_LEAD + config.close_reserve, bar_h]
}

/// Park hit box `[x, y, w, h]` at `left`, after the optional close box.
/// Clamp its width to the remaining tab space.
pub fn park_hit(left: f32, available: f32, bar_h: f32) -> [f32; 4] {
    let width = TAB_PARK_RESERVE.min(available.max(0.0));
    [left, 0.0, width, bar_h]
}

/// Max title width for a tab of width `tab_w`, reserving the left close
/// and park boxes plus the optional right shortcut hint. Never negative.
pub fn title_max_width(tab_w: f32, has_shortcut: bool, config: &TabbarConfig) -> f32 {
    let reserved = TAB_CLOSE_LEAD
        + config.close_reserve
        + TAB_PARK_RESERVE
        + config.gap * 2.0
        + if has_shortcut {
            config.shortcut_reserve
        } else {
            0.0
        };
    (tab_w - reserved).max(0.0)
}

/// Max title width for the lone tab, which spans the whole container and
/// renders without a close box or shortcut hint. Reserve the park button
/// even while it is hidden so hovering never moves the title. Never negative.
pub fn single_tab_title_max_width(tab_w: f32, config: &TabbarConfig) -> f32 {
    (tab_w - SINGLE_TAB_PARK_LEAD - TAB_PARK_RESERVE - config.gap * 2.0).max(0.0)
}

/// Truncate `title` with an ellipsis so `measure(fitted) <= max_width`.
///
/// `measure` maps text to logical width (the overlay passes a font-based
/// measurer; tests pass a stub). Always terminates: worst case returns an
/// empty string when even `…` doesn't fit.
pub fn fit_title(title: &str, max_width: f32, measure: &mut dyn FnMut(&str) -> f32) -> String {
    if max_width <= 0.0 {
        return String::new();
    }
    if measure(title) <= max_width {
        return title.to_string();
    }
    let chars: Vec<char> = title.chars().collect();
    for len in (0..chars.len()).rev() {
        let candidate: String = chars[..len].iter().collect::<String>() + "…";
        if measure(&candidate) <= max_width {
            return candidate;
        }
    }
    String::new()
}

/// Tab-strip element whose hover state is painted: a tab's pill, its close
/// `×`, park `↓`, the `+` button, or the background-tab tray pill. Elsewhere
/// nothing reacts to hover.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StripTarget {
    #[default]
    Empty,
    Tab(u64),
    Close(u64),
    Park(u64),
    NewTab,
    /// The background-tab tray pill (opens/closes its popover).
    BackgroundTray,
}

impl StripTarget {
    /// Stable tab identity for any hit inside a tab cell (body, close `×`, or
    /// park `↓`). Non-tab chrome (`Empty`, `NewTab`, `BackgroundTray`) returns
    /// `None`.
    pub fn tab_id(self) -> Option<u64> {
        match self {
            Self::Tab(id) | Self::Close(id) | Self::Park(id) => Some(id),
            Self::Empty | Self::NewTab | Self::BackgroundTray => None,
        }
    }
}

/// Hovered element at `(x, y)` points, from the interactive rects
/// `[min_x, min_y, max_x, max_y]` recorded by the last painted strip in paint
/// order. Later rects are on top: a close/park box wins over the tab under it,
/// like egui's own hover.
pub fn strip_target_at(targets: &[(StripTarget, [f32; 4])], x: f32, y: f32) -> StripTarget {
    targets
        .iter()
        .rev()
        .find(|(_, r)| x >= r[0] && x < r[2] && y >= r[1] && y < r[3])
        .map_or(StripTarget::Empty, |(target, _)| *target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TabbarConfig;

    fn cfg() -> TabbarConfig {
        TabbarConfig::default()
    }

    fn drag_layout() -> DragLayout {
        DragLayout {
            viewport: [100.0, 5.0, 500.0, 35.0],
            left: 100.0,
            width: 100.0,
            count: 4,
        }
    }

    fn pressed_drag() -> TabDrag {
        let mut drag = TabDrag::default();
        drag.begin(Some((42, [100.0, 5.0, 200.0, 35.0])), [150.0, 20.0]);
        drag
    }

    #[test]
    fn move_index_matches_remove_then_insert_for_every_position() {
        for len in 1..10 {
            for from in 0..len {
                for to in 0..len {
                    let mut tabs: Vec<_> = (0..len).collect();
                    let moved = tabs.remove(from);
                    tabs.insert(to, moved);
                    for old in 0..len {
                        assert_eq!(tabs[index_after_move(old, from, to)], old);
                    }
                }
            }
        }
    }

    #[test]
    fn drag_threshold_is_horizontal_and_activates_once_without_committing() {
        let mut drag = pressed_drag();
        assert!(drag.captures_pointer());
        assert_eq!(drag.moved([155.0, 100.0]), None);
        assert!(!drag.dragging());
        assert_eq!(drag.moved([156.0, 20.0]), Some(42));
        assert_eq!(drag.moved([350.0, 20.0]), None);
        assert_eq!(drag.preview(drag_layout()).unwrap().to, 2);
        assert_eq!(drag.drop_action(drag_layout(), 0), None);
        assert!(drag.suppress_clicks());
        assert!(drag.release());
        assert!(!drag.captures_pointer());
        assert_eq!(
            drag.drop_action(drag_layout(), 0),
            Some(TabMove { id: 42, to: 2 })
        );
        drag.finish_frame();
        assert_eq!(drag.drop_action(drag_layout(), 0), None);
        assert!(!drag.dragging());
        assert!(!drag.release());
    }

    #[test]
    fn drop_uses_the_grab_fraction_current_width_and_scrolled_origin() {
        let mut drag = TabDrag::default();
        // Grab near the right edge, not the centre. Motion alone must not
        // immediately jump to the neighbouring slot.
        drag.begin(Some((8, [300.0, 5.0, 400.0, 35.0])), [390.0, 20.0]);
        drag.moved([383.0, 20.0]);
        assert_eq!(drag.preview(drag_layout()).unwrap().to, 2);
        // Recompute after a resize + horizontal scroll; no stored tab index or
        // pixel offset survives as an identity/layout assumption.
        let layout = DragLayout {
            left: -100.0,
            width: 200.0,
            ..drag_layout()
        };
        drag.moved([185.0, 20.0]);
        assert_eq!(drag.preview(layout).unwrap().to, 1);
        drag.release();
        assert_eq!(drag.drop_action(layout, 2), Some(TabMove { id: 8, to: 1 }));
        assert_eq!(
            drag.preview(layout).unwrap().left,
            100.0,
            "release snaps to the final slot"
        );
    }

    #[test]
    fn invalid_or_outside_drops_do_not_reorder_or_turn_into_clicks() {
        for outside in [[99.0, 20.0], [500.0, 20.0], [350.0, 35.0], [350.0, 100.0]] {
            let mut drag = pressed_drag();
            drag.moved(outside);
            drag.release();
            assert_eq!(drag.drop_action(drag_layout(), 0), None);
            assert!(drag.suppress_clicks());
        }
        let mut drag = pressed_drag();
        drag.moved([450.0, 20.0]);
        drag.pointer_gone();
        drag.release();
        assert_eq!(drag.drop_action(drag_layout(), 0), None);
        for count in [0, 1] {
            assert!(
                drag.preview(DragLayout {
                    count,
                    ..drag_layout()
                })
                .is_none()
            );
        }
        let mut click = pressed_drag();
        click.release();
        assert_eq!(click.drop_action(drag_layout(), 0), None);
        assert!(!click.suppress_clicks());
    }

    #[test]
    fn leaving_the_window_after_releasing_inside_does_not_change_the_drop() {
        let mut drag = pressed_drag();
        drag.moved([350.0, 20.0]);
        drag.release();
        drag.pointer_gone();
        assert_eq!(
            drag.drop_action(drag_layout(), 0),
            Some(TabMove { id: 42, to: 2 })
        );
    }

    #[test]
    fn cancel_source_exit_and_focus_loss_keep_only_the_matching_release() {
        for focus_loss in [false, true] {
            let mut drag = pressed_drag();
            drag.moved([350.0, 20.0]);
            if focus_loss {
                drag.focus_lost();
                assert!(
                    !drag.captures_pointer(),
                    "a missing outside release cannot stick capture"
                );
            } else {
                drag.retain_source(false);
                assert!(drag.captures_pointer());
            }
            assert_eq!(drag.moved([450.0, 20.0]), None);
            assert!(drag.release());
            assert!(drag.suppress_clicks());
            assert_eq!(drag.drop_action(drag_layout(), 0), None);
            drag.finish_frame();
            assert!(!drag.release());
            drag.begin(None, [480.0, 20.0]);
            assert!(!drag.suppress_clicks(), "a new press retires cancellation");
            assert_eq!(
                drag.moved([110.0, 20.0]),
                None,
                "close/plus cannot start a drag"
            );
            assert!(!drag.dragging());
        }
    }

    #[test]
    fn edge_scroll_is_clamped_and_stops_outside_in_the_middle_or_after_release() {
        let layout = DragLayout {
            count: 10,
            ..drag_layout()
        };
        let mut drag = pressed_drag();
        drag.moved([499.0, 20.0]);
        assert!(drag.scroll_offset(layout, 0.0, 1.0 / 60.0) > 0.0);
        assert_eq!(drag.scroll_offset(layout, 600.0, 1.0), 600.0);
        assert_eq!(
            drag.scroll_offset(drag_layout(), 0.0, 1.0),
            0.0,
            "no overflow"
        );
        drag.moved([100.0, 20.0]);
        assert!(drag.scroll_offset(layout, 100.0, 1.0 / 60.0) < 100.0);
        assert_eq!(drag.scroll_offset(layout, 0.0, 1.0), 0.0);
        for pos in [[300.0, 20.0], [499.0, 50.0], [501.0, 20.0]] {
            drag.moved(pos);
            assert_eq!(drag.scroll_offset(layout, 100.0, 1.0), 100.0);
        }
        drag.moved([499.0, 20.0]);
        drag.release();
        assert_eq!(drag.scroll_offset(layout, 100.0, 1.0), 100.0);
        let mut drag = pressed_drag();
        drag.moved([499.0, 20.0]);
        drag.cancel();
        assert_eq!(drag.scroll_offset(layout, 100.0, 1.0), 100.0);
    }

    #[test]
    fn close_hit_sits_at_tab_left_edge() {
        let cfg = cfg();
        assert_eq!(close_hit(0.0, 38.0, &cfg), [0.0, 0.0, 24.0, 38.0]);
        assert_eq!(close_hit(180.0, 38.0, &cfg), [180.0, 0.0, 24.0, 38.0]);
    }

    #[test]
    fn park_hit_follows_the_close_box_or_starts_at_the_left_for_a_lone_tab() {
        let cfg = cfg();
        for tab_x in [0.0, 180.0] {
            let close = close_hit(tab_x, 38.0, &cfg);
            assert_eq!(
                park_hit(close[0] + close[2], 180.0 - close[2], 38.0),
                [tab_x + 24.0, 0.0, 14.0, 38.0],
            );
        }
        assert_eq!(park_hit(0.0, 180.0, 38.0), [0.0, 0.0, 14.0, 38.0]);
        assert_eq!(park_hit(180.0, 10.0, 38.0), [180.0, 0.0, 10.0, 38.0]);
        assert_eq!(park_hit(180.0, 0.0, 38.0), [180.0, 0.0, 0.0, 38.0]);
    }

    #[test]
    fn strip_hover_follows_painted_rects_with_controls_on_top() {
        let targets = [
            (StripTarget::Tab(0), [84.0, 5.0, 284.0, 33.0]),
            (StripTarget::Close(0), [84.0, 5.0, 108.0, 33.0]),
            (StripTarget::Park(0), [108.0, 5.0, 132.0, 33.0]),
            (StripTarget::Tab(1), [284.0, 5.0, 484.0, 33.0]),
            (StripTarget::Close(1), [284.0, 5.0, 308.0, 33.0]),
            (StripTarget::Park(1), [308.0, 5.0, 332.0, 33.0]),
            (StripTarget::NewTab, [492.0, 5.0, 520.0, 33.0]),
        ];
        assert_eq!(strip_target_at(&targets, 200.0, 20.0), StripTarget::Tab(0));
        assert_eq!(strip_target_at(&targets, 90.0, 20.0), StripTarget::Close(0));
        assert_eq!(strip_target_at(&targets, 120.0, 20.0), StripTarget::Park(0));
        // Shared edges belong to the right-hand tab, once.
        assert_eq!(
            strip_target_at(&targets, 284.0, 20.0),
            StripTarget::Close(1)
        );
        assert_eq!(strip_target_at(&targets, 400.0, 20.0), StripTarget::Tab(1));
        assert_eq!(strip_target_at(&targets, 320.0, 20.0), StripTarget::Park(1));
        assert_eq!(strip_target_at(&targets, 500.0, 20.0), StripTarget::NewTab);
        // Traffic lights, insets and the gap before `+` react to nothing.
        for (x, y) in [(30.0, 20.0), (200.0, 2.0), (488.0, 20.0), (600.0, 20.0)] {
            assert_eq!(strip_target_at(&targets, x, y), StripTarget::Empty);
        }
        assert_eq!(strip_target_at(&[], 200.0, 20.0), StripTarget::Empty);
    }

    #[test]
    fn title_max_width_reserves_both_left_controls_and_the_right_shortcut() {
        let mut cfg = cfg();
        // 180 - 4 - 20 - 14 - 2*4 - 34 = 100 with shortcut.
        assert_eq!(title_max_width(180.0, true, &cfg), 100.0);
        // 180 - 4 - 20 - 14 - 2*4 = 134 without shortcut.
        assert_eq!(title_max_width(180.0, false, &cfg), 134.0);
        assert_eq!(title_max_width(10.0, true, &cfg), 0.0);
        cfg.shortcut_reserve = 10.0;
        assert_eq!(title_max_width(180.0, true, &cfg), 124.0);
    }

    #[test]
    fn single_tab_title_max_width_reserves_the_park_control_and_side_gaps() {
        let cfg = cfg();
        // No close box or shortcut reserve: 180 - 8 - 14 - 2*4 = 150.
        assert_eq!(single_tab_title_max_width(180.0, &cfg), 150.0);
        assert_eq!(single_tab_title_max_width(0.0, &cfg), 0.0);
    }

    #[test]
    fn shortcut_label_first_nine_only() {
        assert_eq!(shortcut_label(0), Some("⌘1".to_string()));
        assert_eq!(shortcut_label(8), Some("⌘9".to_string()));
        assert_eq!(shortcut_label(9), None);
        assert_eq!(shortcut_label(99), None);
    }

    #[test]
    fn tab_width_splits_equally_then_scrolls() {
        let cfg = cfg();
        // 2 tabs split 50/50, 3 tabs 33/33/33 — no maximum.
        assert_eq!(tab_width(600.0, 2, &cfg), 300.0);
        assert_eq!(tab_width(600.0, 3, &cfg), 200.0);
        assert_eq!(tab_width(1200.0, 3, &cfg), 400.0);
        // Narrow windows shrink to the minimum, then scroll.
        assert_eq!(tab_width(240.0, 3, &cfg), cfg.min_tab_width);
        assert_eq!(tab_width(0.0, 3, &cfg), cfg.min_tab_width);
        assert_eq!(tab_width(600.0, 0, &cfg), cfg.min_tab_width);
    }

    #[test]
    fn fit_title_passes_through_when_narrow() {
        let mut m = |s: &str| s.chars().count() as f32 * 8.0;
        assert_eq!(fit_title("hi", 144.0, &mut m), "hi");
    }

    #[test]
    fn fit_title_truncates_with_ellipsis() {
        let mut m = |s: &str| s.chars().count() as f32 * 8.0;
        // 144pt / 8 = 18 chars max; 17 chars + ellipsis.
        let out = fit_title("abcdefghijklmnopqrstuvwxyz", 144.0, &mut m);
        assert_eq!(out, "abcdefghijklmnopq…");
        assert!(m(&out) <= 144.0);
    }

    #[test]
    fn fit_title_empty_when_nothing_fits() {
        let mut m = |s: &str| s.chars().count() as f32 * 8.0;
        assert_eq!(fit_title("hi", 0.0, &mut m), "");
        assert_eq!(fit_title("hi", 4.0, &mut m), "");
    }

    #[test]
    fn fit_title_handles_multibyte_boundaries() {
        let mut m = |s: &str| s.chars().count() as f32 * 8.0;
        let out = fit_title("héllo wörld", 40.0, &mut m);
        // 5 chars max: 4 chars + ellipsis, split on char boundary.
        assert_eq!(out, "héll…");
        assert!(out.is_char_boundary(out.len()));
    }

    #[test]
    fn traffic_reserve_matches_platform() {
        let cfg = cfg();
        if cfg!(target_os = "macos") {
            assert_eq!(TRAFFIC_LIGHTS_WIDTH_POINTS, 64.0);
        } else {
            assert_eq!(TRAFFIC_LIGHTS_WIDTH_POINTS, 0.0);
        }
        assert_eq!(
            leading_inset_points(&cfg),
            cfg.inset_x + TRAFFIC_LIGHTS_WIDTH_POINTS
        );
    }

    #[test]
    fn container_and_plus_math() {
        let cfg = cfg();
        let leading = leading_inset_points(&cfg);
        assert_eq!(
            container_width_points(800.0, 0, &cfg),
            800.0 - leading - cfg.inset_x - cfg.plus_diameter - cfg.plus_gap
        );
        assert_eq!(container_width_points(0.0, 0, &cfg), 0.0);
        let p = plus_rect(800.0, 0, &cfg);
        assert_eq!(
            p[0],
            leading + container_width_points(800.0, 0, &cfg) + cfg.plus_gap
        );
        assert_eq!(p[1], cfg.inset_y);
        assert_eq!((p[2], p[3]), (cfg.plus_diameter, cfg.plus_diameter));
        assert_eq!(800.0 - (p[0] + p[2]), cfg.inset_x);
        assert_eq!(tray_rect(800.0, 0, &cfg), None);

        // A background tray takes one more gap + pill before the trailing
        // margin, and never overlaps `+` or the tab container.
        let p_bg = plus_rect(800.0, 3, &cfg);
        let tray = tray_rect(800.0, 3, &cfg).unwrap();
        assert_eq!(tray[0], p_bg[0] + p_bg[2] + cfg.plus_gap);
        assert_eq!(tray[2], cfg.plus_diameter);
        assert_eq!(800.0 - (tray[0] + tray[2]), cfg.inset_x);
        assert!(container_width_points(800.0, 3, &cfg) < container_width_points(800.0, 0, &cfg));
        assert_eq!(
            plus_rect(800.0, 3, &cfg)[0],
            leading + container_width_points(800.0, 3, &cfg) + cfg.plus_gap
        );
        // Two digits get a little more room; a narrow window clamps at 0.
        assert!(background_tray_width(12, &cfg) > background_tray_width(3, &cfg));
        assert_eq!(container_width_points(10.0, 3, &cfg), 0.0);
    }

    #[test]
    fn titlebar_drag_hit_testing() {
        let cfg = cfg();
        let bar_h = 38.0;
        let screen_w = 800.0;
        let mid_y = cfg.inset_y + 4.0;
        // Hidden bar: nothing is draggable.
        assert!(!is_titlebar_drag(
            400.0,
            10.0,
            screen_w,
            0.0,
            &cfg,
            StripTarget::Empty,
            0,
        ));
        // On a tab: not draggable.
        assert!(!is_titlebar_drag(
            leading_inset_points(&cfg) + 4.0,
            mid_y,
            screen_w,
            bar_h,
            &cfg,
            StripTarget::Empty,
            0,
        ));
        // On the `+` button: not draggable.
        let p = plus_rect(screen_w, 0, &cfg);
        assert!(!is_titlebar_drag(
            p[0] + 1.0,
            p[1] + 1.0,
            screen_w,
            bar_h,
            &cfg,
            StripTarget::Empty,
            0,
        ));
        // Trailing margin past the `+` button: draggable.
        assert!(is_titlebar_drag(
            screen_w - 2.0,
            mid_y,
            screen_w,
            bar_h,
            &cfg,
            StripTarget::Empty,
            0,
        ));
        // Vertical inset above the tab row, inside the container x-range:
        // draggable.
        assert!(is_titlebar_drag(
            leading_inset_points(&cfg) + 100.0,
            2.0,
            screen_w,
            bar_h,
            &cfg,
            StripTarget::Empty,
            0,
        ));
        // Left margin: draggable on plain platforms, traffic lights on macOS.
        if cfg!(target_os = "macos") {
            assert!(!is_titlebar_drag(
                4.0,
                mid_y,
                screen_w,
                bar_h,
                &cfg,
                StripTarget::Empty,
                0,
            ));
        } else {
            assert!(is_titlebar_drag(
                4.0,
                mid_y,
                screen_w,
                bar_h,
                &cfg,
                StripTarget::Empty,
                0,
            ));
        }
        // The tray pill is a painted control, never window-drag chrome.
        let tray = tray_rect(screen_w, 2, &cfg).unwrap();
        let (tx, ty) = (tray[0] + 1.0, tray[1] + 1.0);
        assert!(!is_titlebar_drag(
            tx,
            ty,
            screen_w,
            bar_h,
            &cfg,
            StripTarget::BackgroundTray,
            2,
        ));
        assert!(!is_titlebar_drag(
            tx,
            ty,
            screen_w,
            bar_h,
            &cfg,
            StripTarget::Empty,
            2,
        ));
    }

    #[test]
    fn painted_controls_win_over_empty_chrome_geometry_during_layout_transitions() {
        let cfg = cfg();
        // Geometric fallback alone considers this trailing margin draggable.
        // A control painted here by the previous layout must still own its hit.
        let (x, y) = (798.0, 20.0);
        assert!(is_titlebar_drag(
            x,
            y,
            800.0,
            38.0,
            &cfg,
            StripTarget::Empty,
            0,
        ));
        for target in [
            StripTarget::Tab(42),
            StripTarget::Close(42),
            StripTarget::Park(42),
            StripTarget::NewTab,
            StripTarget::BackgroundTray,
        ] {
            assert!(
                !is_titlebar_drag(x, y, 800.0, 38.0, &cfg, target, 0),
                "{target:?}"
            );
        }
    }

    #[test]
    fn badges_list_non_empty_states_waiting_first() {
        let status = StatusSummary {
            idle: 1,
            working: 2,
            blocked: 3,
            done: 0,
            error: 1,
        };
        let items: Vec<_> = badges(&status).collect();
        assert_eq!(
            items,
            vec![
                (BadgeKind::Blocked, 3),
                (BadgeKind::Working, 2),
                (BadgeKind::Error, 1),
                (BadgeKind::Idle, 1),
            ]
        );
        assert_eq!(badges(&StatusSummary::default()).count(), 0);
    }

    #[test]
    fn fit_badges_drops_trailing_items_and_keeps_the_title_minimum() {
        // One item: gap 6 + icon 10 + gap 3 + text 7 = 26.
        assert_eq!(fit_badges(&[7.0], 100.0), (1, 26.0));
        assert_eq!(fit_badges(&[7.0, 7.0, 7.0], 120.0), (3, 78.0));
        // 32 kept for the title: 68 of 100 fits two items.
        assert_eq!(fit_badges(&[7.0, 7.0, 7.0], 100.0), (2, 52.0));
        assert_eq!(fit_badges(&[7.0], 50.0), (0, 0.0));
        assert_eq!(fit_badges(&[7.0], -5.0), (0, 0.0));
        assert_eq!(fit_badges(&[], 100.0), (0, 0.0));
    }

    #[test]
    fn title_and_badge_are_centred_together() {
        // No badge: the title is centred in its region.
        assert_eq!(title_badge_layout(10.0, 100.0, 40.0, 0.0), (40.0, 86.0));
        // Short title + 26pt badge: the group (66) is centred, the badge
        // follows the text after one item gap.
        let (title_x, badge_x) = title_badge_layout(10.0, 100.0, 40.0, 26.0);
        assert_eq!(title_x, 27.0);
        assert_eq!(badge_x, 27.0 + 40.0 + BADGE_ITEM_GAP);
        // Fitted title fills the rest: the group starts at the region edge.
        assert_eq!(title_badge_layout(10.0, 100.0, 74.0, 26.0).0, 10.0);
        assert_eq!(title_badge_layout(10.0, 0.0, 0.0, 0.0).0, 10.0);
    }

    #[test]
    fn glow_pulses_then_settles_without_further_frames() {
        let t0 = Instant::now();
        let (start, next) = glow(t0, t0, AttentionMode::Pulse);
        assert!(
            (start - GLOW_STEADY).abs() < 1e-6,
            "starts at the steady level"
        );
        assert_eq!(next, Duration::from_millis(16));
        // Peak of the first breath.
        let (peak, _) = glow(t0, t0 + GLOW_PULSE / 4, AttentionMode::Pulse);
        assert!((peak - 1.0).abs() < 1e-3, "{peak}");
        // Near the end the next frame lands exactly on the settle point.
        let late = t0 + GLOW_PULSE - Duration::from_millis(5);
        assert_eq!(
            glow(t0, late, AttentionMode::Pulse).1,
            Duration::from_millis(5)
        );
        for at in [GLOW_PULSE, GLOW_PULSE * 10] {
            assert_eq!(
                glow(t0, t0 + at, AttentionMode::Pulse),
                (GLOW_STEADY, Duration::MAX)
            );
        }
        assert_eq!(
            glow(t0, t0, AttentionMode::Static),
            (GLOW_STEADY, Duration::MAX)
        );
        assert_eq!(glow(t0, t0, AttentionMode::Off), (0.0, Duration::MAX));
        assert_eq!(AttentionMode::from_config("static"), AttentionMode::Static);
        assert_eq!(AttentionMode::from_config("off"), AttentionMode::Off);
        assert_eq!(AttentionMode::from_config("pulse"), AttentionMode::Pulse);
    }

    #[test]
    fn strip_target_tab_id_covers_whole_tab_cell_only() {
        assert_eq!(StripTarget::Tab(7).tab_id(), Some(7));
        assert_eq!(StripTarget::Close(7).tab_id(), Some(7));
        assert_eq!(StripTarget::Park(7).tab_id(), Some(7));
        assert_eq!(StripTarget::Empty.tab_id(), None);
        assert_eq!(StripTarget::NewTab.tab_id(), None);
        assert_eq!(StripTarget::BackgroundTray.tab_id(), None);
    }

    #[test]
    fn context_menu_pos_clamps_to_window_edges_and_rejects_non_finite() {
        let menu = [228.0, 240.0];
        let screen = [800.0, 600.0];
        // Normal click inside the window stays at the cursor.
        assert_eq!(context_menu_pos([180.0, 24.0], screen, menu), [180.0, 24.0]);
        // Click near the right/bottom edges pulls back inside the margin.
        assert_eq!(
            context_menu_pos([790.0, 580.0], screen, menu),
            [
                800.0 - 228.0 - CONTEXT_MENU_MARGIN,
                600.0 - 240.0 - CONTEXT_MENU_MARGIN
            ]
        );
        // Tiny window clamps to the leading margin rather than going negative.
        assert_eq!(
            context_menu_pos([50.0, 50.0], [100.0, 100.0], menu),
            [CONTEXT_MENU_MARGIN, CONTEXT_MENU_MARGIN]
        );
        // Non-finite coordinates fall back to the margin.
        assert_eq!(
            context_menu_pos([f32::NAN, f32::INFINITY], screen, menu),
            [CONTEXT_MENU_MARGIN, CONTEXT_MENU_MARGIN]
        );
    }

    #[test]
    fn park_shortcut_label_follows_config_and_platform() {
        let mut input = crate::config::InputConfig::default();
        if cfg!(target_os = "macos") {
            assert_eq!(park_shortcut_label(&input).as_deref(), Some("⌘B"));
            input.background_super = false;
            assert_eq!(park_shortcut_label(&input).as_deref(), Some("Ctrl+Shift+B"));
        } else {
            assert_eq!(park_shortcut_label(&input).as_deref(), Some("Ctrl+Shift+B"));
            input.background_ctrl_shift = false;
            assert_eq!(park_shortcut_label(&input).as_deref(), Some("Super+B"));
        }
        input.background_super = false;
        input.background_ctrl_shift = false;
        assert_eq!(park_shortcut_label(&input), None);
        input.background_super = true;
        input.background_key = "   ".into();
        assert_eq!(park_shortcut_label(&input), None);
    }

    #[test]
    fn hover_card_pos_anchors_below_tab_and_clamps_to_edges() {
        let card = [HOVER_CARD_WIDTH, 96.0];
        let screen = [800.0, 600.0];
        // Tab narrower than card: centered under tab directly under the bar.
        // Tab center = 220, card half-width = 140 => x = 80.
        assert_eq!(
            hover_card_pos([120.0, 5.0, 320.0, 33.0], 38.0, screen, card),
            [80.0, 38.0 + HOVER_CARD_GAP]
        );
        // Tab wider than card: centered under tab.
        // Tab center = 300, card half-width = 140 => x = 160.
        assert_eq!(
            hover_card_pos([100.0, 5.0, 500.0, 33.0], 38.0, screen, card),
            [160.0, 38.0 + HOVER_CARD_GAP]
        );
        // Leftmost narrow tab: clamped so the card stays inside the left margin.
        assert_eq!(
            hover_card_pos([10.0, 5.0, 130.0, 33.0], 38.0, screen, card),
            [HOVER_CARD_MARGIN, 42.0]
        );
        // Rightmost tab: clamped so the card stays inside the right margin.
        assert_eq!(
            hover_card_pos([640.0, 5.0, 760.0, 33.0], 38.0, screen, card),
            [800.0 - HOVER_CARD_WIDTH - HOVER_CARD_MARGIN, 42.0]
        );
        // Non-finite inputs (either tab edge or bar height) fall back safely.
        assert_eq!(
            hover_card_pos([f32::NAN, 0.0, 100.0, 38.0], f32::INFINITY, screen, card),
            [HOVER_CARD_MARGIN, HOVER_CARD_MARGIN]
        );
        assert_eq!(
            hover_card_pos([100.0, 0.0, f32::NAN, 38.0], 38.0, screen, card),
            [HOVER_CARD_MARGIN, 42.0]
        );
    }

    #[test]
    fn popover_hover_card_pos_places_left_of_popover_or_below_on_narrow_windows() {
        let card = [HOVER_CARD_WIDTH, 96.0];
        // Wide window: popover on the right, card sits to its left aligned to row.
        let popover = [490.0, 44.0, 762.0, 200.0];
        let row = [496.0, 100.0, 720.0, 126.0];
        assert_eq!(
            popover_hover_card_pos(popover, row, 38.0, [800.0, 600.0], card),
            [490.0 - HOVER_CARD_WIDTH - HOVER_CARD_POPOVER_GAP, 100.0]
        );
        // Row near the bottom of a short window clamps vertically above bottom edge.
        let low_row = [496.0, 560.0, 720.0, 586.0];
        assert_eq!(
            popover_hover_card_pos(popover, low_row, 38.0, [800.0, 600.0], card),
            [
                490.0 - HOVER_CARD_WIDTH - HOVER_CARD_POPOVER_GAP,
                600.0 - 96.0 - HOVER_CARD_MARGIN
            ]
        );
        // Narrow window where left placement won't fit: falls back below popover.
        let narrow_popover = [140.0, 44.0, 412.0, 180.0];
        assert_eq!(
            popover_hover_card_pos(narrow_popover, row, 38.0, [450.0, 600.0], card),
            [412.0 - HOVER_CARD_WIDTH, 180.0 + HOVER_CARD_POPOVER_GAP]
        );
    }

    #[test]
    fn cpu_and_memory_formatting_matches_chrome_si_conventions() {
        assert_eq!(
            compute_cpu_percent(100_000_000, 150_000_000, Duration::from_secs(1)),
            Some(5.0)
        );
        // Multi-core load exceeds 100% per-core.
        assert_eq!(
            compute_cpu_percent(0, 3_400_000_000, Duration::from_secs(1)),
            Some(340.0)
        );
        // Decreasing counters (reparented orphan exit) clamp to 0%.
        assert_eq!(
            compute_cpu_percent(500, 200, Duration::from_secs(1)),
            Some(0.0)
        );
        assert_eq!(compute_cpu_percent(0, 100, Duration::ZERO), None);

        assert_eq!(format_cpu_percent(0.0), "0.0%");
        assert_eq!(format_cpu_percent(-1.0), "0.0%");
        assert_eq!(format_cpu_percent(f32::NAN), "0.0%");
        assert_eq!(format_cpu_percent(14.24), "14.2%");
        assert_eq!(format_cpu_percent(99.96), "100%");
        assert_eq!(format_cpu_percent(340.4), "340%");

        assert_eq!(format_memory_bytes(0), "0 B");
        assert_eq!(format_memory_bytes(512), "512 B");
        assert_eq!(format_memory_bytes(840_000), "840 KB");
        assert_eq!(format_memory_bytes(999_600), "1.0 MB");
        assert_eq!(format_memory_bytes(42_500_000), "42.5 MB");
        assert_eq!(format_memory_bytes(248_000_000), "248 MB");
        assert_eq!(format_memory_bytes(999_600_000), "1.00 GB");
        assert_eq!(format_memory_bytes(1_420_000_000), "1.42 GB");
        assert_eq!(format_memory_bytes(128_400_000_000), "128.4 GB");

        assert_eq!(truncate_card_text("hello", 10), "hello");
        assert_eq!(truncate_card_text("hello world", 6), "hello…");
    }
}
