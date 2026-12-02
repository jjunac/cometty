mod background;
mod blocks;
pub(crate) mod confirm_ui;
mod frame;
#[cfg(test)]
mod gpu_tests;
mod log_ui;
mod overlay;
mod pane_slot;
mod search_ui;
mod settings_ui;
mod tabbar_ui;
pub(crate) mod text;
mod theme_preview;
pub(crate) mod update_ui;
mod whatsnew_ui;

use background::{BG_SHADER, BgVertex};

use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use cosmic_text::Metrics;
#[cfg(test)]
use cosmic_text::{Buffer, Wrap};
use glyphon::{
    Cache, FontSystem, Resolution, SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer,
    Viewport,
};
use wgpu::MultisampleState;

use crate::config::{Config, FontConfig};
use crate::grid::Cell;
use crate::theme::Theme;

pub(crate) fn scaled_metrics(base: f32, scale: f32, font: &FontConfig) -> (f32, f32, f32) {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let font_size = base * s;
    (
        font_size,
        font_size * font.line_height_factor,
        font_size * font.cell_width_factor,
    )
}

pub(crate) fn clamp_surface_size(width: u32, height: u32, max_dim: u32) -> (u32, u32) {
    let max_dim = max_dim.max(1);
    (width.max(1).min(max_dim), height.max(1).min(max_dim))
}

/// macOS/Metal fullscreen stripe workaround.
///
/// On Intel Iris Plus GPUs (MacBookPro16,x and relatives), a drawable that
/// is exactly the size of the display — i.e. native fullscreen — makes the
/// Metal driver paint the *cleared* background as dense vertical stripes
/// (`wgpu#3415`, `pixels#394`). Everything drawn as geometry (text, our bg
/// quads, the egui chrome) stays correct, which is why only the terminal
/// background is corrupted. A drawable one pixel narrower is unaffected;
/// the cost is a single cropped column at the right edge.
///
/// No-op on windowed windows and on every other platform.
pub(crate) fn shrink_fullscreen_surface(width: u32, height: u32, fullscreen: bool) -> (u32, u32) {
    // The Metal backend is the only one affected; the parameter is unused
    // (but still part of the cross-platform signature) elsewhere.
    let _ = fullscreen;
    #[cfg(target_os = "macos")]
    if fullscreen && width > 1 {
        return (width - 1, height);
    }
    (width, height)
}

/// Rate-limit slow-frame debug logs: at most one every 2s, so a
/// sustained slowdown is visible without flooding the log panel.
/// Free function so it is unit-testable without a `Renderer` (which
/// needs a window + GPU).
fn slow_log_due(last: &mut Option<Instant>, now: Instant) -> bool {
    if last.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(2)) {
        *last = Some(now);
        true
    } else {
        false
    }
}

/// Surface recovery must not depend on a cursor blink. Back off persistent
/// failures so an unavailable surface cannot create another repaint loop.
fn surface_retry_delay(failures: &mut u8) -> Duration {
    let delay = Duration::from_millis((16_u64 << (*failures).min(6)).min(1000));
    *failures = failures.saturating_add(1);
    delay
}

/// Pointer motion that is not painted accumulates in egui's pending input
/// until the next frame. Collapse the trailing run of motion events to the
/// newest one: egui only needs the latest position (or departure), and moving
/// the mouse over the terminal for minutes must not queue thousands of events.
/// Button, wheel and key events always request a frame, which drains the
/// input, so they never sit inside that run.
fn coalesce_pointer_motion(events: &mut Vec<egui::Event>) {
    let motion = |event: &egui::Event| {
        matches!(
            event,
            egui::Event::PointerMoved(_) | egui::Event::PointerGone
        )
    };
    let run = events
        .iter()
        .rev()
        .take_while(|event| motion(event))
        .count();
    if run > 1 {
        let newest = events.len() - 1;
        events.drain(events.len() - run..newest);
    }
}

/// Pick the lowest-latency vsync present mode the surface supports:
/// `Mailbox` never blocks the CPU on acquire and never queues stale
/// frames (no tearing); elsewhere fall back to `AutoVsync`.
/// Free function so it is unit-testable without a GPU surface.
fn pick_present_mode(supported: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    if supported.contains(&wgpu::PresentMode::Mailbox) {
        wgpu::PresentMode::Mailbox
    } else {
        wgpu::PresentMode::AutoVsync
    }
}

/// Next `(force_enable, cached)` state for [`Renderer::ensure_terminal_ime`].
///
/// egui owns window IME while one of its text fields is focused; when that
/// field loses focus, `egui-winit` calls `set_ime_allowed(false)`. The
/// terminal must take IME back on the next frame, or dead keys (macOS
/// US-Intl `' " ` ~`) stop producing any text for the rest of the session.
/// The cached state keeps a steady terminal from re-sending
/// `set_ime_allowed(true)` every frame, which could interrupt an in-progress
/// composition.
fn terminal_ime_step(
    settings_open: bool,
    egui_text_focused: bool,
    terminal_ime_on: bool,
) -> (bool, bool) {
    if settings_open || egui_text_focused {
        // egui drives IME (or the panel owns the keyboard); re-arm the
        // terminal hand-off for the frame after control comes back.
        (false, false)
    } else if terminal_ime_on {
        (false, true)
    } else {
        (true, true)
    }
}

/// egui chrome input for [`Renderer::render`]: tab strip + overlay scrollbar.
/// Grouped so `render` stays under the clippy arg limit.
pub struct ScrollCtx<'a> {
    pub window: &'a winit::window::Window,
    /// Foreground tabs only (the main strip).
    pub tabs: &'a [crate::tabbar::TabLabel],
    /// Parked tabs shown by the tray popover.
    pub background_tabs: &'a [crate::tabbar::BackgroundTabLabel],
    /// Active foreground index, or `None` while peeking a background tab.
    pub active_tab: Option<usize>,
    /// The parked tab currently shown in place, if any.
    pub peeking: Option<u64>,
    /// Total tabs (foreground + background) decide the bar's visibility.
    pub total_tabs: usize,
    pub bg_popover_open: bool,
    /// Open tab right-click context menu view, if any.
    pub tab_menu: Option<crate::tabbar::TabContextMenuView>,
    /// Visible tab hover card snapshot (strip tab or background-popover row).
    pub tab_hover_card: Option<crate::tabbar::TabHoverCardView>,
    pub tab_drag: &'a mut crate::tabbar::TabDrag,
    pub settings: &'a mut crate::app::settings::SettingsPanel,
    pub config: &'a mut Config,
    pub logs: &'a mut crate::app::logs::LogsPanel,
    /// Open "What's new" window (drawn by `whatsnew_ui`); `None` hides it.
    pub whatsnew: Option<&'a mut crate::app::whatsnew::WhatsNewWindow>,
    /// Shared with the global logger; only locked while the panel is open.
    pub log_buffer: &'a std::sync::Arc<std::sync::Mutex<crate::logbuf::LogBuffer>>,
    /// Per-tab find bar (query/matches state; drawn by `search_ui`).
    pub search: &'a mut crate::app::search::SearchPanel,
    pub input_notice: Option<&'a str>,
    /// App-wide update notice (drawn by `update_ui`); `None` hides it.
    pub update_notice: Option<&'a crate::update::state::UpdateNotice>,
    /// Active close-confirmation modal (drawn by `confirm_ui`); `None` hides it.
    pub confirm_close: Option<&'a crate::app::confirm::ConfirmClose>,
    /// A pane of this tab is zoomed: show the "Zoomed" badge.
    pub pane_zoomed: bool,
    /// Hovered prompt indicator in the left gutter (passive tooltip) and the
    /// rect of the pane it belongs to; `None` hides it.
    pub prompt_hover: Option<(crate::prompt::PromptGutterHover, crate::panes::Rect)>,
}

/// Scrollbar inputs for one pane.
pub struct PaneScroll<'a> {
    pub ui: &'a mut crate::scrollbar::ScrollbarUi,
    pub total: usize,
    pub visible: usize,
    pub offset: usize,
    pub is_alt: bool,
}

/// Everything [`Renderer::render`] needs to draw one pane: where it goes,
/// what it shows, and how it is highlighted. A frame draws every visible pane
/// of the active tab; the renderer keeps shaped text and background geometry
/// per `id`, so only panes whose `version` moved are reshaped.
pub struct PaneView<'a> {
    /// Session-unique pane ID (the key of the renderer's per-pane caches).
    pub id: u64,
    /// The pane's rectangle in device pixels, including its prompt gutter.
    pub rect: crate::panes::Rect,
    /// Snapshot of the pane's visible rows.
    pub rows: &'a [Vec<Cell>],
    pub version: u64,
    pub cursor: CursorCtx,
    pub highlights: HighlightCtx<'a>,
    /// This pane receives keyboard input.
    pub focused: bool,
    /// Something in this pane wanted attention while it was unseen.
    pub attention: bool,
    pub scroll: PaneScroll<'a>,
}

/// Pane dividers and decoration for one frame.
pub struct PaneChrome<'a> {
    /// Divider strips between panes (empty for a single pane).
    pub dividers: &'a [crate::panes::Rect],
    /// Unfocused-pane dimming, `0.0..=1.0` (ignored for a single pane).
    pub dim: f32,
    /// Outline the focused pane.
    pub focus_border: bool,
    /// The one visible pane is a zoomed split (outlined and badged so the
    /// hidden panes are not forgotten).
    pub zoomed: bool,
}

/// Highlight inputs for [`Renderer::render`]: text selection + find
/// matches + link hint underlines + prompt gutter indicators. Grouped so
/// `render` stays under the clippy arg limit.
pub struct HighlightCtx<'a> {
    pub selection: Option<((usize, usize), (usize, usize))>,
    pub search: Option<&'a crate::search::SearchView>,
    /// Link/URL underline runs while the hint modifier is held.
    pub links: Option<&'a crate::links::HintView>,
    /// Visible `OSC 133` prompt exit-status indicators in the left gutter.
    pub prompts: Option<&'a crate::prompt::PromptMarksView>,
}

/// Cursor input for [`Renderer::render`]: position + visibility + shape.
/// Grouped so `render` stays under the clippy arg limit.
#[derive(Clone, Copy, Debug)]
pub struct CursorCtx {
    pub pos: (usize, usize),
    pub visible: bool,
    pub shape: crate::grid::CursorShape,
    /// Window focus: an unfocused block cursor is drawn hollow.
    pub focused: bool,
}

/// [`Renderer::render`] output: scrollbar scrolling plus tab-strip actions
/// the app applies after the frame (switch/close/new/reorder). Tab actions carry
/// stable identities rather than indices into a possibly changed tab list.
pub struct RenderOutput {
    /// True only after a frame was actually submitted and presented.
    pub presented: bool,
    /// Scrollbar interaction this frame: the pane and its new scroll offset.
    pub scroll_to: Option<(u64, usize)>,
    pub selected_tab: Option<u64>,
    pub close_tab: Option<u64>,
    /// Move this foreground tab into the background tray (strip `↓`).
    pub park_tab: Option<u64>,
    pub new_tab: bool,
    pub reordered_tab: Option<crate::tabbar::TabMove>,
    /// Tray badge clicked: open/close the background-tab popover.
    pub toggle_bg_popover: bool,
    /// Show this parked tab in place (popover row click).
    pub peek_tab: Option<u64>,
    /// Move this parked tab back to the main strip (popover `↑`).
    pub unpark_tab: Option<u64>,
    /// Tab right-click context menu action chosen this frame.
    pub tab_context_action: Option<crate::tabbar::TabContextAction>,
    /// Find-bar buttons clicked this frame (next/prev/close).
    pub search: search_ui::SearchUiOutput,
    /// Updater action clicked this frame (Settings check or notice button).
    pub update_action: Option<update_ui::UpdateAction>,
    /// Close-confirmation modal button clicked this frame.
    pub confirm_action: Option<confirm_ui::ConfirmAction>,
    /// Earliest delay egui wants the next frame after (`Duration::MAX` =
    /// idle); see [`OverlayOutput::egui_repaint_delay`].
    pub egui_repaint_delay: std::time::Duration,
    /// Transient surface recovery, independent of cursor/egui animation.
    pub retry_after: Option<Duration>,
}

/// All inputs baked into glyphon's prepared instances for one pane. The
/// revision belongs to the pane's shaped buffer, not its grid counter; the
/// frame's keys (one per pane, in draw order) are compared as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PreparedTextKey {
    id: u64,
    revision: u64,
    width: u32,
    height: u32,
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
    default_color: glyphon::Color,
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    font_system: FontSystem,
    resolved_font: String,
    swash_cache: SwashCache,
    viewport: Viewport,
    atlas: TextAtlas,
    text_renderer: TextRenderer,
    bg_pipeline: wgpu::RenderPipeline,
    /// Per-pane shaped text, retained background geometry, and vertex
    /// buffers, keyed by pane ID (see [`pane_slot::PaneSlot`]).
    slots: HashMap<u64, pane_slot::PaneSlot>,
    /// Frame counter stamping each slot's last use, for bounded eviction.
    frame_no: u64,
    /// Slot IDs and vertex counts drawn this frame, in pane order.
    pane_draws: Vec<(u64, u32)>,
    /// Dividers and borders (small, shared by all panes) and what the GPU
    /// buffer last received.
    chrome_buf: wgpu::Buffer,
    chrome_capacity: usize,
    chrome_verts: Vec<BgVertex>,
    chrome_uploaded: Vec<BgVertex>,
    theme: Theme,
    user_config: Config,
    base_font_size: f32,
    scale_factor: f32,
    max_surface_dim: u32,
    pub font_size: f32,
    pub line_height: f32,
    pub cell_width: f32,
    width: u32,
    height: u32,
    /// True while the surface is configured for a display-sized (fullscreen)
    /// drawable: feeding [`shrink_fullscreen_surface`].
    fullscreen: bool,
    /// Painted find-bar rect (logical points), for press hit-testing.
    search_bar_rect: Option<egui::Rect>,
    /// Painted update-notice rects (logical points) from the last pass;
    /// empty while the notice is hidden or the pass was skipped.
    update_notice_rects: update_ui::NoticeRects,
    /// Painted close-confirmation modal rects (logical points) from the last pass.
    confirm_close_rects: confirm_ui::ConfirmRects,
    tabbar_ui: tabbar_ui::TabbarUi,
    /// Cached "terminal forced window IME on" state (see
    /// [`Self::ensure_terminal_ime`]). Cleared while egui owns a text field
    /// or the settings panel, so the hand-off re-asserts when control
    /// returns to the terminal.
    ime_terminal_enabled: bool,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    /// Natural-advance cache for fixed-cell normalization (see
    /// `renderer::text::AdvanceCache`); cleared when family/size changes.
    advance_cache: text::AdvanceCache,
    /// Keys of the glyph instances last prepared, one per pane in draw
    /// order (`None` = nothing valid is prepared).
    prepared_text: Option<Vec<PreparedTextKey>>,
    /// Scratch for this frame's keys, reused to avoid a per-frame allocation.
    text_keys: Vec<PreparedTextKey>,
    /// Last slow-frame log (see `slow_log_due`): rate-limits the
    /// debug probes so a sustained slowdown can't flood the log panel.
    last_slow_log: Option<Instant>,
    surface_failures: u8,
    /// Surface loss can be retried; confirmed device loss cannot. Stop new
    /// uploads until restart rather than growing work against a dead queue.
    device_lost: Arc<AtomicBool>,
}

impl frame::Backend for Renderer {
    type CommandBuffer = wgpu::CommandBuffer;

    fn is_device_lost(&self) -> bool {
        self.device_lost.load(Ordering::Relaxed)
    }

    fn submit(&mut self, commands: impl IntoIterator<Item = wgpu::CommandBuffer>) {
        self.queue.submit(commands);
    }

    fn update_texture(&mut self, id: egui::TextureId, delta: &egui::epaint::ImageDelta) {
        self.egui_renderer
            .update_texture(&self.device, &self.queue, id, delta);
    }

    fn free_texture(&mut self, id: egui::TextureId) {
        self.egui_renderer.free_texture(&id);
    }
}

impl Renderer {
    pub fn new(
        window: std::sync::Arc<winit::window::Window>,
        width: u32,
        height: u32,
        scale_factor: f32,
        theme: Theme,
        user_config: &Config,
    ) -> anyhow::Result<Self> {
        let scale_factor = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        let base_font_size = user_config.font.size;
        let (font_size, line_height, cell_width) =
            scaled_metrics(base_font_size, scale_factor, &user_config.font);

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance.create_surface(window.clone())?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))?;
        let device_desc_default = wgpu::DeviceDescriptor {
            label: Some("cometty"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        };
        let (device, queue) = match pollster::block_on(adapter.request_device(&device_desc_default))
        {
            Ok(pair) => pair,
            Err(_) => pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("cometty"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_defaults(),
                ..Default::default()
            }))?,
        };
        let device_lost = Arc::new(AtomicBool::new(false));
        let lost = Arc::clone(&device_lost);
        device.set_device_lost_callback(move |reason, message| {
            if !lost.swap(true, Ordering::Relaxed) && reason == wgpu::DeviceLostReason::Unknown {
                log::error!("graphics device lost: {message}; rendering disabled until restart");
            }
        });
        let max_surface_dim = device
            .limits()
            .max_texture_dimension_2d
            .min(adapter.limits().max_texture_dimension_2d)
            .max(1);
        let (clamped_w, clamped_h) = clamp_surface_size(width, height, max_surface_dim);
        if clamped_w != width.max(1) || clamped_h != height.max(1) {
            log::warn!(
                "clamping surface size {width}x{height} to {clamped_w}x{clamped_h} (limit {max_surface_dim})"
            );
        }

        let mut config = surface
            .get_default_config(&adapter, clamped_w, clamped_h)
            .ok_or_else(|| anyhow::anyhow!("surface not supported"))?;
        config.present_mode = pick_present_mode(&surface.get_capabilities(&adapter).present_modes);
        log::debug!("present mode -> {:?}", config.present_mode);
        config.width = clamped_w;
        config.height = clamped_h;
        surface.configure(&device, &config);
        let format = config.format;

        let mut font_system = FontSystem::new();
        text::configure_shaping_cache(&mut font_system);
        let resolved_font = text::resolved_font_name(&font_system, &user_config.font.family);
        let swash_cache = SwashCache::new();
        let cache = Cache::new(&device);
        let viewport = Viewport::new(&device, &cache);
        let mut atlas = TextAtlas::new(&device, &queue, &cache, format);
        let text_renderer =
            TextRenderer::new(&mut atlas, &device, MultisampleState::default(), None);
        // Fixed-cell advances come from per-span `letter_spacing` (see
        // `renderer::text`); `monospace_width` rounding stays off.

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bg"),
            source: wgpu::ShaderSource::Wgsl(BG_SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("bg layout"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let bg_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("bg pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(BgVertex::desc())],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let chrome_capacity = CHROME_VERTEX_CAPACITY;
        let chrome_buf = pane_slot::new_vertex_buffer(&device, chrome_capacity);

        let egui_ctx = egui::Context::default();
        egui_ctx.set_visuals(theme.to_egui_visuals());
        // App-owned `Cmd/Ctrl + +/-/0` zooms the terminal font, not egui chrome
        // (scaling egui would desync tab-bar height and pointer coordinates).
        egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let mut egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            window.as_ref(),
            Some(scale_factor),
            None,
            Some(max_surface_dim as usize),
        );
        egui_state.set_max_texture_side(max_surface_dim as usize);
        let egui_renderer = egui_wgpu::Renderer::new(&device, format, Default::default());

        let mut r = Self {
            device,
            queue,
            surface,
            config,
            font_system,
            resolved_font,
            swash_cache,
            viewport,
            atlas,
            text_renderer,
            bg_pipeline,
            slots: HashMap::new(),
            frame_no: 0,
            pane_draws: Vec::new(),
            chrome_buf,
            chrome_capacity,
            chrome_verts: Vec::new(),
            chrome_uploaded: Vec::new(),
            theme,
            user_config: user_config.clone(),
            base_font_size,
            scale_factor,
            max_surface_dim,
            font_size,
            line_height,
            cell_width,
            width: clamped_w,
            height: clamped_h,
            // The startup window is never created fullscreen; a later
            // fullscreen resize goes through `resize`.
            fullscreen: false,
            search_bar_rect: None,
            update_notice_rects: update_ui::NoticeRects::default(),
            confirm_close_rects: confirm_ui::ConfirmRects::default(),
            tabbar_ui: tabbar_ui::TabbarUi::default(),
            ime_terminal_enabled: false,
            egui_ctx,
            egui_state,
            egui_renderer,
            advance_cache: text::AdvanceCache::new(),
            prepared_text: None,
            text_keys: Vec::new(),
            last_slow_log: None,
            surface_failures: 0,
            device_lost,
        };
        r.update_viewport(clamped_w, clamped_h);
        log::debug!(
            "renderer ready: surface {clamped_w}x{clamped_h} @ {scale_factor}x, cell {cell_width:.2}x{line_height:.2}, theme {}",
            r.theme.name
        );
        Ok(r)
    }

    #[allow(dead_code)]
    pub fn theme(&self) -> Theme {
        self.theme
    }

    /// Swap the active theme. Forces a text rebuild on the next render so
    /// future theme switching (CLI flag / config / keybind) just calls this.
    pub fn set_theme(&mut self, theme: Theme) {
        if self.theme != theme {
            log::debug!(
                "theme -> {} (bold_is_bright={})",
                theme.name,
                theme.bold_is_bright
            );
            self.theme = theme;
            self.egui_ctx.set_visuals(theme.to_egui_visuals());
            // Span colors changed: hashes would falsely hit.
            self.reset_shaping();
        }
    }

    /// Live-apply settings edits: refresh the cached user config, re-derive
    /// font metrics from the effective base size (preserving session zoom when
    /// `[font] size` itself did not change), and force a rebuild. Theme itself
    /// flows through [`Self::set_theme`].
    pub fn apply_config(&mut self, config: &Config, base_font_size: f32) {
        let size_changed = (self.base_font_size - base_font_size).abs() >= f32::EPSILON;
        let metrics_changed = self.user_config.font != config.font || size_changed;
        self.user_config = config.clone();
        if !metrics_changed {
            return;
        }
        self.base_font_size = base_font_size;
        self.resolved_font = text::resolved_font_name(&self.font_system, &config.font.family);
        let (font_size, line_height, cell_width) =
            scaled_metrics(self.base_font_size, self.scale_factor, &config.font);
        self.font_size = font_size;
        self.line_height = line_height;
        self.cell_width = cell_width;
        // Family/size may have changed: drop cached natural advances.
        self.advance_cache.clear();
        self.font_system.shape_run_cache.clear();
        // Metrics feed every span's advance: hashes would falsely hit.
        self.reset_shaping();
    }

    /// Update the live logical font size (session zoom). Re-derives scaled cell
    /// metrics and drops shaping caches without mutating `user_config.font`.
    /// Returns true when the size actually changed.
    pub fn set_base_font_size(&mut self, base_font_size: f32) -> bool {
        if !base_font_size.is_finite() || base_font_size <= 0.0 {
            return false;
        }
        if (base_font_size - self.base_font_size).abs() < f32::EPSILON {
            return false;
        }
        self.base_font_size = base_font_size;
        let (font_size, line_height, cell_width) = scaled_metrics(
            self.base_font_size,
            self.scale_factor,
            &self.user_config.font,
        );
        self.font_size = font_size;
        self.line_height = line_height;
        self.cell_width = cell_width;
        self.advance_cache.clear();
        self.font_system.shape_run_cache.clear();
        self.reset_shaping();
        true
    }

    /// Forward a winit window event to egui. Call at the top of the
    /// `WindowEvent` handler; when `consumed` is true the event was over
    /// egui chrome (scrollbar) and terminal handling should be skipped.
    pub fn on_window_event(
        &mut self,
        window: &winit::window::Window,
        event: &winit::event::WindowEvent,
    ) -> egui_winit::EventResponse {
        self.egui_state.on_window_event(window, event)
    }

    /// True while an egui text field holds keyboard focus (find-bar query,
    /// log filter, settings inputs). Anything else — unfocused, or focus
    /// on chrome — means the terminal owns keystrokes.
    pub fn text_edit_focused(&self) -> bool {
        self.egui_ctx.text_edit_focused()
    }

    /// Drop whatever egui keyboard focus exists (stale chrome/text focus
    /// after the pointer moved back to the grid). No-op when unfocused.
    pub fn surrender_egui_focus(&mut self) {
        if let Some(id) = self.egui_ctx.memory(|m| m.focused()) {
            self.egui_ctx.memory_mut(|m| m.surrender_focus(id));
        }
    }

    /// Keep window IME on while the terminal owns the keyboard (settings
    /// closed, no egui text field focused). egui enables IME only for its
    /// own text fields; without this, macOS dead keys (`" ' ` ~` on
    /// US-Intl) produce neither text nor `Ime` events and vanish before
    /// any handler runs. Normal keys are unaffected: without marked text
    /// winit still emits plain `KeyboardInput`.
    ///
    /// egui disables IME again when its last text field loses focus (find
    /// bar, log filter, settings input), so this cannot be a one-shot
    /// force: the cached flag is reset whenever egui owns a field and
    /// re-asserted on the frame after it lets go (see
    /// [`terminal_ime_step`]). A steady terminal never re-sends, so an
    /// in-progress composition is not disturbed.
    fn ensure_terminal_ime(&mut self, window: &winit::window::Window, settings_open: bool) {
        let (force, cached) = terminal_ime_step(
            settings_open,
            self.text_edit_focused(),
            self.ime_terminal_enabled,
        );
        self.ime_terminal_enabled = cached;
        if force {
            window.set_ime_allowed(true);
        }
    }

    /// Update the DPI scale factor. Font metrics are re-derived so logical
    /// text size stays constant across 1x/2x displays.
    /// Returns true if the scale changed.
    pub fn set_scale_factor(&mut self, scale: f32) -> bool {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        if (scale - self.scale_factor).abs() < f32::EPSILON {
            return false;
        }
        log::debug!("scale factor -> {scale}x");
        self.scale_factor = scale;
        let (font_size, line_height, cell_width) = scaled_metrics(
            self.base_font_size,
            self.scale_factor,
            &self.user_config.font,
        );
        self.font_size = font_size;
        self.line_height = line_height;
        self.cell_width = cell_width;
        // Scaled size changed: drop cached natural advances.
        self.advance_cache.clear();
        self.font_system.shape_run_cache.clear();
        // Metrics feed every span's advance: hashes would falsely hit.
        self.reset_shaping();
        true
    }

    fn update_viewport(&mut self, width: u32, height: u32) {
        self.width = width.max(1);
        self.height = height.max(1);
        // CPU layout changes immediately. The glyphon uniform upload waits
        // until acquisition succeeds, so resize/restore failures cannot queue
        // unsubmitted writes outside the frame cleanup boundary. Each pane's
        // buffer is resized from its own rect at the next frame.
        self.reset_shaping();
    }

    /// No shaped row hash may be trusted: metrics, theme, scale, or size
    /// changed, so every pane reshapes on its next frame.
    fn reset_shaping(&mut self) {
        for slot in self.slots.values_mut() {
            slot.reset_shaping();
        }
    }

    /// Resize the surface. `fullscreen` marks a drawable that covers the
    /// display exactly (native fullscreen / screen-sized window): on macOS
    /// the surface is then shrunk by one pixel to dodge the Metal stripe
    /// bug, see [`shrink_fullscreen_surface`]. The flag is part of the
    /// cache key, so entering/leaving fullscreen without a size change
    /// still reconfigures.
    pub fn resize(&mut self, width: u32, height: u32, fullscreen: bool) {
        if width == 0 || height == 0 {
            return;
        }
        let (clamped_w, clamped_h) = clamp_surface_size(width, height, self.max_surface_dim);
        if clamped_w != width || clamped_h != height {
            log::warn!(
                "clamping surface size {width}x{height} to {clamped_w}x{clamped_h} (limit {})",
                self.max_surface_dim
            );
        }
        let (surf_w, surf_h) = shrink_fullscreen_surface(clamped_w, clamped_h, fullscreen);
        if surf_w == self.width && surf_h == self.height && fullscreen == self.fullscreen {
            return;
        }
        if surf_w != clamped_w || surf_h != clamped_h {
            log::debug!(
                "macos fullscreen stripe workaround: surface {surf_w}x{surf_h} (window {width}x{height})"
            );
        }
        self.fullscreen = fullscreen;
        self.config.width = surf_w;
        self.config.height = surf_h;
        if !self.device_lost.load(Ordering::Relaxed) {
            self.surface.configure(&self.device, &self.config);
        }
        self.update_viewport(surf_w, surf_h);
    }

    /// Current DPI scale factor (for tab-bar / grid-size math in `App`).
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Tab-bar height in physical pixels at the current scale.
    /// Hidden (0.0) for a single tab off macOS; callers pass `tab_count`.
    pub fn tab_bar_px(&self, tab_count: usize) -> f32 {
        crate::app::tab::tab_bar_px(self.scale_factor, tab_count, &self.user_config.tabbar)
    }

    /// Left prompt-indicator gutter width in physical pixels (`0.0` when off).
    pub fn prompt_gutter_px(&self) -> f32 {
        crate::app::tab::prompt_gutter_px(self.scale_factor, &self.user_config.terminal)
    }

    /// Forget the cached grid version so the next `render` reshapes text.
    /// Required on tab switch: two tabs can share a version counter while
    /// holding different content.
    pub fn invalidate(&mut self) {
        for slot in self.slots.values_mut() {
            slot.invalidate();
        }
    }

    /// Map physical pixels to a visible `(col, row)` cell of the pane that
    /// occupies `rect` and shows a `cols` x `rows` grid. `None` outside it
    /// (including its prompt gutter).
    pub fn cell_in_pane(
        &self,
        rect: crate::panes::Rect,
        (cols, rows): (usize, usize),
        x: f32,
        y: f32,
    ) -> Option<(usize, usize)> {
        let gutter = self.prompt_gutter_px();
        if x < rect.x as f32 + gutter || y < rect.y as f32 {
            return None;
        }
        crate::selection::cell_at_pos(
            x - rect.x as f32 - gutter,
            y - rect.y as f32,
            self.cell_width,
            self.line_height,
            cols,
            rows,
        )
    }

    /// Like [`Self::cell_in_pane`], clamping to the pane's nearest edge cell.
    pub fn cell_in_pane_clamped(
        &self,
        rect: crate::panes::Rect,
        (cols, rows): (usize, usize),
        x: f32,
        y: f32,
    ) -> Option<(usize, usize)> {
        let gutter = self.prompt_gutter_px();
        crate::selection::cell_at_pos_clamped(
            x - rect.x as f32 - gutter,
            y - rect.y as f32,
            self.cell_width,
            self.line_height,
            cols,
            rows,
        )
    }

    /// Visible view row under physical `(x, y)` inside the prompt gutter of
    /// the pane at `rect` showing `rows` rows.
    pub fn prompt_gutter_row_in(
        &self,
        rect: crate::panes::Rect,
        rows: usize,
        x: f32,
        y: f32,
    ) -> Option<usize> {
        let gutter = self.prompt_gutter_px();
        if gutter <= 0.0 || !x.is_finite() || !y.is_finite() {
            return None;
        }
        let (left, top) = (rect.x as f32, rect.y as f32);
        if x < left || x >= left + gutter || y < top {
            return None;
        }
        if !self.line_height.is_finite() || self.line_height <= 0.0 {
            return None;
        }
        let row = ((y - top) / self.line_height).floor() as usize;
        (row < rows).then_some(row)
    }

    /// True when physical `x` is on the scrollbar strip at the right edge of
    /// the pane at `rect`.
    pub fn over_scrollbar_in(&self, rect: crate::panes::Rect, x_phys: f32) -> bool {
        let scale = self.scale_factor.max(1.0);
        let (left, right) = (rect.x as f32 / scale, rect.right() as f32 / scale);
        let x = x_phys / scale;
        x >= left
            && x < right
            && crate::scrollbar::hit_test(x - left, right - left, &self.user_config.scrollbar)
    }

    /// True when physical `y` falls on the tab-bar chrome (never when the
    /// bar is hidden, e.g. a single tab off macOS).
    pub fn over_tab_bar(&self, y_phys: f32, tab_count: usize) -> bool {
        y_phys.is_finite() && y_phys < self.tab_bar_px(tab_count)
    }

    /// True when physical `(x, y)` falls on the painted find bar (only
    /// meaningful while it is open; the app gates on its own state).
    pub fn over_search_bar(&self, x_phys: f32, y_phys: f32) -> bool {
        let Some(rect) = self.search_bar_rect else {
            return false;
        };
        let scale = self.scale_factor.max(1.0);
        rect.contains(egui::pos2(x_phys / scale, y_phys / scale))
    }

    /// Update-notice element under physical `(x, y)`, as painted by the
    /// last egui pass; `None` off the notice or while it is hidden.
    pub(crate) fn update_notice_target(
        &self,
        x_phys: f32,
        y_phys: f32,
    ) -> Option<update_ui::NoticeTarget> {
        let scale = self.scale_factor.max(1.0);
        self.update_notice_rects
            .target_at(egui::pos2(x_phys / scale, y_phys / scale))
    }

    /// Close-confirmation modal element under physical `(x, y)` from the last
    /// egui pass.
    pub(crate) fn confirm_close_target(
        &self,
        x_phys: f32,
        y_phys: f32,
    ) -> confirm_ui::ConfirmTarget {
        let scale = self.scale_factor.max(1.0);
        self.confirm_close_rects
            .target_at(egui::pos2(x_phys / scale, y_phys / scale))
    }

    /// Tab-strip element under physical `(x, y)`, as painted by the last
    /// egui pass (horizontal strip scrolling included).
    pub fn tab_strip_target(&self, x_phys: f32, y_phys: f32) -> crate::tabbar::StripTarget {
        let scale = self.scale_factor.max(1.0);
        self.tabbar_ui.target_at(x_phys / scale, y_phys / scale)
    }

    /// Stable source identity and full logical rect, excluding close/park/plus hits.
    pub fn tab_strip_source(&self, x_phys: f32, y_phys: f32) -> Option<(u64, [f32; 4])> {
        let scale = self.scale_factor.max(1.0);
        self.tabbar_ui.source_at(x_phys / scale, y_phys / scale)
    }

    /// True when physical `(x, y)` falls on the open background-tab popover.
    pub fn over_tab_popover(&self, x_phys: f32, y_phys: f32) -> bool {
        let scale = self.scale_factor.max(1.0);
        self.tabbar_ui
            .popover_contains(x_phys / scale, y_phys / scale)
    }

    /// Parked tab ID whose body rect in the open background-tab popover lies
    /// under physical `(x, y)` (excluding the row's `↑` unpark and `×` close
    /// buttons).
    pub fn popover_tab_at(&self, x_phys: f32, y_phys: f32) -> Option<u64> {
        let scale = self.scale_factor.max(1.0);
        self.tabbar_ui
            .popover_row_at(x_phys / scale, y_phys / scale)
    }

    /// True when physical `(x, y)` falls on the open tab context menu.
    pub fn over_tab_menu(&self, x_phys: f32, y_phys: f32) -> bool {
        let scale = self.scale_factor.max(1.0);
        self.tabbar_ui.menu_contains(x_phys / scale, y_phys / scale)
    }

    /// egui owns the pointer, for example while dragging the scrollbar.
    pub fn egui_is_using_pointer(&self) -> bool {
        self.egui_ctx.egui_is_using_pointer()
    }

    /// Pointer motion that requests no frame: keep only the newest pending
    /// pointer event in egui's input, see [`coalesce_pointer_motion`].
    pub fn coalesce_pointer_motion(&mut self) {
        coalesce_pointer_motion(&mut self.egui_state.egui_input_mut().events);
    }

    /// Queue a synthetic egui input event (e.g. Edit menu Cut/Copy/Paste/
    /// Select All routed to a focused egui text field).
    pub fn push_egui_event(&mut self, event: egui::Event) {
        self.egui_state.egui_input_mut().events.push(event);
    }

    /// Thin orchestrator: rebuild text on version change, paint bg +
    /// overlay, then submit the frame. Heavy lifting lives in
    /// `text` / `background` / `overlay`.
    /// Draw one frame: every pane of the active tab in its own rectangle,
    /// the dividers between them, and the egui chrome.
    pub fn render(
        &mut self,
        panes: &mut [PaneView<'_>],
        chrome: PaneChrome<'_>,
        scroll: ScrollCtx<'_>,
    ) -> anyhow::Result<RenderOutput> {
        let mut result = frame::run(self, |renderer, frame| {
            let result = renderer.render_frame(panes, &chrome, scroll, frame);
            if result.is_err() {
                // An error can leave atlas/instance state partially replaced.
                renderer.prepared_text = None;
            }
            result
        });
        // Loss may also be reported by the upload-only cleanup submission.
        if self.device_lost.load(Ordering::Relaxed) {
            self.prepared_text = None;
            if let Ok(out) = &mut result {
                out.retry_after = None;
                out.egui_repaint_delay = Duration::MAX;
            }
        }
        result
    }

    /// Theme a pane is shaped and painted under: the session theme, dimmed
    /// for unfocused panes of a split tab.
    fn pane_theme(&self, focused: bool, dim: f32) -> Theme {
        if focused || dim <= 0.0 {
            self.theme
        } else {
            self.theme.with_pane_dim(dim)
        }
    }

    /// Create `id`'s slot on first use.
    fn ensure_slot(&mut self, id: u64, theme: Theme) {
        let metrics = Metrics::new(self.font_size, self.line_height);
        let (device, font_system) = (&self.device, &mut self.font_system);
        self.slots
            .entry(id)
            .or_insert_with(|| pane_slot::PaneSlot::new(device, font_system, metrics, theme));
    }

    /// Keep the most recently used slots of panes that were not drawn this
    /// frame (a quick tab switch back reuses their shaped rows) and drop the
    /// rest, so memory follows what the user can reach, not what ever existed.
    fn evict_idle_slots(&mut self) {
        let frame = self.frame_no;
        let mut idle: Vec<(u64, u64)> = self
            .slots
            .iter()
            .filter(|(_, slot)| slot.last_used != frame)
            .map(|(id, slot)| (slot.last_used, *id))
            .collect();
        if idle.len() <= MAX_IDLE_SLOTS {
            return;
        }
        idle.sort_unstable();
        let drop = idle.len() - MAX_IDLE_SLOTS;
        for (_, id) in idle.into_iter().take(drop) {
            self.slots.remove(&id);
        }
    }

    fn render_frame(
        &mut self,
        panes: &mut [PaneView<'_>],
        chrome: &PaneChrome<'_>,
        scroll: ScrollCtx<'_>,
        frame_uploads: &mut frame::Frame,
    ) -> anyhow::Result<RenderOutput> {
        // Latency probe: per-keystroke reshape + submit cost. Slow-only,
        // rate-limited debug logs; the fast path stays silent.
        let render_start = Instant::now();
        let dim = if panes.len() > 1 { chrome.dim } else { 0.0 };
        let gutter = self.prompt_gutter_px();
        self.frame_no = self.frame_no.wrapping_add(1);
        let rebuild_start = Instant::now();
        for view in panes.iter() {
            let theme = self.pane_theme(view.focused, dim);
            self.ensure_slot(view.id, theme);
            let size = pane_text_size(view.rect, gutter);
            let frame_no = self.frame_no;
            let Some(slot) = self.slots.get_mut(&view.id) else {
                continue;
            };
            slot.last_used = frame_no;
            // A new theme (focus change) or size can reflow layout: hashes
            // would falsely hit.
            if slot.theme != theme || slot.size != size {
                slot.theme = theme;
                slot.size = size;
                slot.reset_shaping();
            }
            if view.version != slot.last_version {
                let _timing = crate::perf::measure(crate::perf::Metric::Rebuild);
                self.rebuild_pane_text(view.id, view.version, view.rows);
            }
        }
        self.evict_idle_slots();
        let rebuild_elapsed = rebuild_start.elapsed();
        if rebuild_elapsed >= Duration::from_millis(8)
            && slow_log_due(&mut self.last_slow_log, Instant::now())
        {
            log::debug!("slow text rebuild {rebuild_elapsed:?}");
        }

        let overlay_start = Instant::now();
        let overlay_timing = crate::perf::measure(crate::perf::Metric::Overlay);
        let overlay::OverlayOutput {
            scroll_to,
            selected_tab,
            close_tab,
            park_tab,
            new_tab,
            reordered_tab,
            toggle_bg_popover,
            peek_tab,
            unpark_tab,
            tab_context_action,
            search,
            update_action,
            confirm_action,
            paint_jobs,
            screen_descriptor,
            textures_delta,
            egui_repaint_delay,
        } = self.paint_overlay(panes, scroll);
        drop(overlay_timing);
        let overlay_elapsed = overlay_start.elapsed();

        let mut out = RenderOutput {
            presented: false,
            retry_after: None,
            scroll_to,
            selected_tab,
            close_tab,
            park_tab,
            new_tab,
            reordered_tab,
            toggle_bg_popover,
            peek_tab,
            unpark_tab,
            tab_context_action,
            search,
            update_action,
            confirm_action,
            egui_repaint_delay,
        };

        // egui input/actions/platform output still progress on skipped frames.
        // Apply deltas now; the common boundary flushes them on every returned
        // failure and frees textures only after that submission.
        if !frame_uploads.update_textures(self, textures_delta) {
            out.egui_repaint_delay = Duration::MAX;
            return Ok(out);
        }

        let acquire_start = Instant::now();
        let acquire_timing = crate::perf::measure(crate::perf::Metric::Acquire);
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f)
            | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Timeout => {
                out.retry_after = Some(surface_retry_delay(&mut self.surface_failures));
                crate::perf::add(crate::perf::Metric::Skipped, 1);
                return Ok(out);
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                // Visibility/restoration events wake us; do not poll an
                // explicitly occluded surface with an animation timer.
                crate::perf::add(crate::perf::Metric::Skipped, 1);
                return Ok(out);
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.prepared_text = None;
                if !self.device_lost.load(Ordering::Relaxed) {
                    self.surface.configure(&self.device, &self.config);
                    out.retry_after = Some(surface_retry_delay(&mut self.surface_failures));
                } else {
                    out.egui_repaint_delay = Duration::MAX;
                }
                crate::perf::add(crate::perf::Metric::Skipped, 1);
                return Ok(out);
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                crate::perf::add(crate::perf::Metric::Skipped, 1);
                return Ok(out);
            }
        };
        self.surface_failures = 0;
        drop(acquire_timing);
        // Acquire is timed separately: with queued vsync it blocks for the
        // previous frame's blank, which dwarfs real CPU work.
        let acquire_elapsed = acquire_start.elapsed();
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let bg_start = Instant::now();
        let bg_timing = crate::perf::measure(crate::perf::Metric::Background);
        let panes_ro: &[PaneView<'_>] = panes;
        let Some(()) = frame_uploads.upload(self, |renderer| {
            renderer.viewport.update(
                &renderer.queue,
                Resolution {
                    width: renderer.width,
                    height: renderer.height,
                },
            );
            renderer.paint_panes(panes_ro, chrome, dim);
        }) else {
            out.egui_repaint_delay = Duration::MAX;
            return Ok(out);
        };
        drop(bg_timing);
        let bg_elapsed = bg_start.elapsed();

        // One key per pane, in draw order. Changing any pane's shaped text,
        // rectangle, or the surface re-prepares every glyph instance (they
        // share one prepare call and one atlas).
        let mut keys = std::mem::take(&mut self.text_keys);
        keys.clear();
        for view in panes_ro {
            let Some(slot) = self.slots.get(&view.id) else {
                continue;
            };
            keys.push(PreparedTextKey {
                id: view.id,
                revision: slot.revision,
                width: self.width,
                height: self.height,
                left: (view.rect.x as f32 + gutter).to_bits(),
                top: (view.rect.y as f32).to_bits(),
                right: view.rect.right(),
                bottom: view.rect.bottom(),
                default_color: slot.theme.foreground.as_glyphon_color(),
            });
        }
        let prepare_elapsed = if self.prepared_text.as_deref() != Some(keys.as_slice()) {
            // This atlas is private to this one TextRenderer. Keep the last
            // preparation's glyphs pinned for every reuse frame; only unpin
            // immediately before replacing ALL instances. No atlas writes or
            // allocation may be introduced on the reuse path. glyphon 0.12's
            // trim clears in-use tracking, it does not free texture storage.
            // A failed prepare may have mutated both atlas and instances:
            // never fall back to the previously prepared key after an error.
            self.prepared_text = None;
            self.atlas.trim();
            let prepare_start = Instant::now();
            let _timing = crate::perf::measure(crate::perf::Metric::Prepare);
            let Some(prepared) = frame_uploads.upload(self, |renderer| {
                let areas: Vec<TextArea<'_>> = panes_ro
                    .iter()
                    .filter_map(|view| {
                        let slot = renderer.slots.get(&view.id)?;
                        Some(TextArea {
                            buffer: &slot.buffer,
                            left: view.rect.x as f32 + gutter,
                            top: view.rect.y as f32,
                            scale: 1.0,
                            bounds: TextBounds {
                                left: view.rect.x as i32,
                                top: view.rect.y as i32,
                                right: view.rect.right() as i32,
                                bottom: view.rect.bottom() as i32,
                            },
                            default_color: slot.theme.foreground.as_glyphon_color(),
                            custom_glyphs: &[],
                        })
                    })
                    .collect();
                renderer.text_renderer.prepare(
                    &renderer.device,
                    &renderer.queue,
                    &mut renderer.font_system,
                    &mut renderer.atlas,
                    &renderer.viewport,
                    areas,
                    &mut renderer.swash_cache,
                )
            }) else {
                out.egui_repaint_delay = Duration::MAX;
                return Ok(out);
            };
            prepared?;
            self.prepared_text = Some(keys.clone());
            prepare_start.elapsed()
        } else {
            crate::perf::add(crate::perf::Metric::PrepareReuse, 1);
            Duration::ZERO
        };
        self.text_keys = keys;

        let encode_start = Instant::now();
        let encode_timing = crate::perf::measure(crate::perf::Metric::EncodeSubmit);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("cometty encoder"),
            });
        let Some(callback_commands) = frame_uploads.upload(self, |renderer| {
            renderer.egui_renderer.update_buffers(
                &renderer.device,
                &renderer.queue,
                &mut encoder,
                &paint_jobs,
                &screen_descriptor,
            )
        }) else {
            out.egui_repaint_delay = Duration::MAX;
            return Ok(out);
        };
        {
            let bg = self.theme.background.as_linear_f32_array();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cometty pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: bg[0] as f64,
                            g: bg[1] as f64,
                            b: bg[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            // Pane backgrounds, then dividers/borders over them; text and
            // the egui chrome draw above both.
            pass.set_pipeline(&self.bg_pipeline);
            for &(id, count) in &self.pane_draws {
                if count == 0 {
                    continue;
                }
                let Some(slot) = self.slots.get(&id) else {
                    continue;
                };
                pass.set_vertex_buffer(0, slot.vertex_buf.slice(..));
                pass.draw(0..count, 0..1);
            }
            if !self.chrome_uploaded.is_empty() {
                pass.set_vertex_buffer(0, self.chrome_buf.slice(..));
                pass.draw(0..self.chrome_uploaded.len() as u32, 0..1);
            }
            self.text_renderer
                .render(&self.atlas, &self.viewport, &mut pass)?;
            self.egui_renderer
                .render(&mut pass.forget_lifetime(), &paint_jobs, &screen_descriptor);
        }
        if !frame_uploads.submit(
            self,
            callback_commands.into_iter().chain([encoder.finish()]),
        ) {
            out.egui_repaint_delay = Duration::MAX;
            return Ok(out);
        }
        drop(encode_timing);
        let encode_elapsed = encode_start.elapsed();
        // Timed before `present`: presenting blocks on vsync by design
        // (~16ms on 60Hz), so including it would flag every healthy frame.
        let submit_elapsed = render_start.elapsed();
        if submit_elapsed >= Duration::from_millis(12)
            && slow_log_due(&mut self.last_slow_log, Instant::now())
        {
            log::debug!(
                "slow frame submit={submit_elapsed:?} rebuild={rebuild_elapsed:?} \
                 bg={bg_elapsed:?} overlay={overlay_elapsed:?} \
                 prepare={prepare_elapsed:?} encode={encode_elapsed:?} \
                 acquire={acquire_elapsed:?}"
            );
        }
        {
            let _timing = crate::perf::measure(crate::perf::Metric::Present);
            self.queue.present(frame);
        }
        out.presented = true;
        crate::perf::add(crate::perf::Metric::Presented, 1);
        Ok(out)
    }
}

/// Idle (undrawn) pane slots kept for a quick tab switch back.
const MAX_IDLE_SLOTS: usize = 4;
/// Initial vertex capacity of the shared divider/border buffer.
const CHROME_VERTEX_CAPACITY: usize = 1024;

/// Text layout size for a pane: its rect minus the left prompt gutter.
fn pane_text_size(rect: crate::panes::Rect, gutter: f32) -> (u32, u32) {
    ((rect.w as f32 - gutter).max(1.0) as u32, rect.h.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Cell;

    #[test]
    fn prepared_text_key_ignores_grid_counters_and_tracks_baked_inputs() {
        let key = PreparedTextKey {
            id: 1,
            revision: 1,
            width: 800,
            height: 600,
            left: 6.0_f32.to_bits(),
            top: 38.0_f32.to_bits(),
            right: 800,
            bottom: 600,
            default_color: glyphon::Color::rgb(255, 255, 255),
        };
        let prepared = Some(key);
        // Cursor/selection/search/link/chrome changes alter none of these
        // inputs. Even an invalidated grid can keep all row text hashes.
        let theme = Theme::default();
        let mut rows = vec![test_cells("same shaped text")];
        let mut hashes = vec![text::row_text_hash(&rows[0], &theme)];
        rows[0][0].underline = crate::grid::UnderlineStyle::Double;
        rows[0][1].hyperlink = Some(3);
        assert!(
            text::diff_rows(&mut hashes, &rows, &theme)
                .unwrap()
                .is_empty()
        );
        assert_eq!(prepared, Some(key));
        for changed in [
            PreparedTextKey { id: 2, ..key },
            PreparedTextKey { revision: 2, ..key },
            PreparedTextKey { right: 400, ..key },
            PreparedTextKey { bottom: 300, ..key },
            PreparedTextKey { width: 801, ..key },
            PreparedTextKey { height: 601, ..key },
            PreparedTextKey {
                left: 0.0_f32.to_bits(),
                ..key
            },
            PreparedTextKey {
                top: 0.0_f32.to_bits(),
                ..key
            },
            PreparedTextKey {
                default_color: glyphon::Color::rgb(1, 2, 3),
                ..key
            },
        ] {
            assert_ne!(prepared, Some(changed));
        }
        // A new tab with the same numeric grid counter but different text
        // must replace lines before key construction, advancing the revision.
        rows[0][0].ch = 'X';
        assert_eq!(text::diff_rows(&mut hashes, &rows, &theme), Some(vec![0]));
    }

    #[test]
    fn unpainted_pointer_motion_keeps_one_pending_event() {
        use egui::{Event, PointerButton, pos2};
        let press = Event::PointerButton {
            pos: pos2(1.0, 1.0),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        // Minutes of motion over the grid with no frame in between.
        let mut events = vec![press.clone()];
        for i in 0..10_000 {
            events.push(Event::PointerMoved(pos2(i as f32, 2.0)));
            coalesce_pointer_motion(&mut events);
            if i % 1000 == 0 {
                events.push(Event::PointerGone);
                coalesce_pointer_motion(&mut events);
            }
        }
        // Earlier, painted input is untouched; only the newest motion stays.
        assert_eq!(
            events,
            [press.clone(), Event::PointerMoved(pos2(9999.0, 2.0))]
        );
        events.push(Event::PointerGone);
        coalesce_pointer_motion(&mut events);
        assert_eq!(events, [press, Event::PointerGone]);
        let mut single = vec![Event::PointerMoved(pos2(3.0, 4.0))];
        coalesce_pointer_motion(&mut single);
        assert_eq!(single, [Event::PointerMoved(pos2(3.0, 4.0))]);
    }

    #[test]
    fn surface_retries_back_off_without_a_blink_timer() {
        let mut failures = 0;
        for ms in [16, 32, 64, 128, 256, 512, 1000, 1000] {
            assert_eq!(
                surface_retry_delay(&mut failures),
                Duration::from_millis(ms)
            );
        }
        for _ in 0..300 {
            assert_eq!(surface_retry_delay(&mut failures), Duration::from_secs(1));
        }
        failures = 0; // successful acquisition re-arms the fast first retry
        assert_eq!(
            surface_retry_delay(&mut failures),
            Duration::from_millis(16)
        );
    }

    fn test_cells(text: &str) -> Vec<Cell> {
        text.chars()
            .map(|ch| Cell {
                ch,
                ..Default::default()
            })
            .collect()
    }

    fn production_width_for_rows(rows: &[Vec<Cell>]) -> (f32, f32) {
        let font = crate::config::FontConfig::default();
        let (font_size, line_height, cell_width) = scaled_metrics(16.0, 1.0, &font);
        let mut font_system = FontSystem::new();
        let mut cache = super::text::AdvanceCache::new();
        let theme = Theme::default();
        let family = super::text::font_family(&font.family);
        let features = super::text::terminal_font_features();
        let mut ctx = super::text::NormCtx {
            cell_width,
            font_size,
            line_height,
            family,
            features,
            font_system: &mut font_system,
            cache: &mut cache,
        };
        let lines = super::text::build_buffer_lines(rows, &theme, &mut ctx);
        let metrics = Metrics::new(font_size, line_height);
        let mut buffer = Buffer::new(&mut font_system, metrics);
        buffer.set_wrap(Wrap::None);
        buffer.set_size(Some(800.0), Some(600.0));
        buffer.set_monospace_width(None);
        buffer.lines.clear();
        for line in lines {
            buffer.lines.push(line);
        }
        let n = buffer.lines.len();
        for i in 0..n {
            buffer.line_layout(&mut font_system, i);
        }
        let w = buffer
            .line_layout(&mut font_system, 0)
            .and_then(|ls| ls.first().map(|l| l.w))
            .unwrap_or(0.0);
        (w, cell_width)
    }

    fn production_width_for_text(text: &str) -> (f32, f32) {
        production_width_for_rows(&[test_cells(text)])
    }

    fn build_lines_for_text(
        font_system: &mut FontSystem,
        cache: &mut super::text::AdvanceCache,
        rows: &[Vec<Cell>],
    ) -> Vec<cosmic_text::BufferLine> {
        let font = crate::config::FontConfig::default();
        let (font_size, line_height, cell_width) = scaled_metrics(16.0, 1.0, &font);
        let theme = Theme::default();
        let family = super::text::font_family(&font.family);
        let features = super::text::terminal_font_features();
        let mut ctx = super::text::NormCtx {
            cell_width,
            font_size,
            line_height,
            family,
            features,
            font_system,
            cache,
        };
        super::text::build_buffer_lines(rows, &theme, &mut ctx)
    }

    #[test]
    fn buffer_lines_shape_to_visible_glyphs() {
        // Headless regression test for invisible text: lines pushed directly
        // into a cosmic-text Buffer bypass dirty flags, so they must be laid
        // out explicitly before glyphon can render them.
        let mut font_system = FontSystem::new();
        let metrics = Metrics::new(16.0, 20.0);
        let mut buffer = Buffer::new(&mut font_system, metrics);
        buffer.set_wrap(Wrap::None);
        buffer.set_size(Some(800.0), Some(600.0));

        let rows = vec![test_cells("hello"), test_cells("hi")];
        let mut cache = super::text::AdvanceCache::new();
        buffer.lines.clear();
        for line in build_lines_for_text(&mut font_system, &mut cache, &rows) {
            buffer.lines.push(line);
        }

        // Without explicit layout there are no visible runs (the bug).
        assert_eq!(buffer.layout_runs().count(), 0);

        let n = buffer.lines.len();
        for i in 0..n {
            buffer.line_layout(&mut font_system, i);
        }

        assert!(buffer.layout_runs().count() > 0);
    }

    #[test]
    fn buffer_lines_skip_wide_continuations() {
        let mut font_system = FontSystem::new();
        let mut cache = super::text::AdvanceCache::new();
        let lead = Cell {
            ch: '中',
            extra: None,
            width: 2,
            ..Default::default()
        };
        let cont = Cell {
            ch: ' ',
            extra: None,
            width: 0,
            ..Default::default()
        };
        let a = Cell {
            ch: 'a',
            ..Default::default()
        };
        let rows = vec![vec![lead, cont, a]];
        let lines = build_lines_for_text(&mut font_system, &mut cache, &rows);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text(), "中a");
    }

    #[test]
    fn buffer_lines_shape_block_elements_as_spaces() {
        // Block elements are painted by the renderer as cell-sized rects, so
        // their glyphs must not be shaped (font glyphs leave row gaps).
        let mut font_system = FontSystem::new();
        let mut cache = super::text::AdvanceCache::new();
        let block = Cell {
            ch: '█',
            ..Default::default()
        };
        let half = Cell {
            ch: '▀',
            ..Default::default()
        };
        let a = Cell {
            ch: 'a',
            ..Default::default()
        };
        let shade = Cell {
            ch: '░',
            ..Default::default()
        };
        let rows = vec![vec![block, half, a, shade]];
        let lines = build_lines_for_text(&mut font_system, &mut cache, &rows);
        // `█` and `▀` become spaces (drawn as rects); the shade keeps its
        // glyph (a dither pattern, nothing solid to draw).
        assert_eq!(lines[0].text(), "  a░");
    }

    #[test]
    fn buffer_lines_include_zwj_cluster_once() {
        let mut font_system = FontSystem::new();
        let mut cache = super::text::AdvanceCache::new();
        let cluster = "👨\u{200D}👩\u{200D}👧";
        let mut chars = cluster.chars();
        let first = chars.next().unwrap();
        let rest: String = chars.collect();
        let lead = Cell {
            ch: first,
            extra: Some(rest),
            width: 2,
            ..Default::default()
        };
        let cont = Cell {
            ch: ' ',
            extra: None,
            width: 0,
            ..Default::default()
        };
        let rows = vec![vec![lead, cont]];
        let lines = build_lines_for_text(&mut font_system, &mut cache, &rows);
        assert_eq!(lines[0].text(), cluster);
    }

    #[test]
    fn row_text_hash_tracks_shaping_inputs_only() {
        use super::text::row_text_hash;
        let theme = Theme::default();
        let base = test_cells("hello");
        let h = row_text_hash(&base, &theme);
        // Text, weight, style, and effective-fg changes invalidate.
        assert_ne!(row_text_hash(&test_cells("hellp"), &theme), h);
        let mut bold = base.clone();
        bold[0].bold = true;
        assert_ne!(row_text_hash(&bold, &theme), h);
        let mut italic = base.clone();
        italic[0].italic = true;
        assert_ne!(row_text_hash(&italic, &theme), h);
        let mut fg = base.clone();
        fg[0].fg = crate::theme::Color::Rgb(crate::theme::Rgb { r: 1, g: 2, b: 3 });
        assert_ne!(row_text_hash(&fg, &theme), h);
        // Theme switch updates the effective foreground of default cells.
        assert_ne!(row_text_hash(&base, &Theme::vscode()), h);
        // Inverse swaps the effective foreground.
        let mut inverse = base.clone();
        inverse[0].inverse = true;
        assert_ne!(row_text_hash(&inverse, &theme), h);
        // Decoration-only changes paint via bg quads from the live grid,
        // never text spans: the layout stays valid.
        let mut deco = base.clone();
        deco[1].underline = crate::grid::UnderlineStyle::Single;
        deco[2].hyperlink = Some(7);
        deco[3].bg = crate::theme::Color::Rgb(crate::theme::Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(row_text_hash(&deco, &theme), h);
        // Wide continuations are skipped by shaping: mutating one must
        // not invalidate the line.
        let lead = Cell {
            ch: '中',
            extra: None,
            width: 2,
            ..Default::default()
        };
        let cont = Cell {
            ch: ' ',
            extra: None,
            width: 0,
            ..Default::default()
        };
        let row = vec![lead, cont];
        let mut row2 = row.clone();
        row2[1].ch = 'X';
        row2[1].bold = true;
        assert_eq!(row_text_hash(&row, &theme), row_text_hash(&row2, &theme));
    }

    #[test]
    fn diff_rows_reports_changed_indices_once() {
        use super::text::{diff_rows, row_text_hash};
        let theme = Theme::default();
        let rows_a = vec![test_cells("a"), test_cells("b")];
        let mut hashes: Vec<u64> = rows_a
            .iter()
            .map(|row| row_text_hash(row, &theme))
            .collect();
        // Identical rows: no work.
        assert_eq!(diff_rows(&mut hashes, &rows_a, &theme), Some(vec![]));
        // One edit: index reported, hashes updated in place.
        let mut rows_b = rows_a.clone();
        rows_b[1] = test_cells("c");
        assert_eq!(diff_rows(&mut hashes, &rows_b, &theme), Some(vec![1]));
        assert_eq!(diff_rows(&mut hashes, &rows_b, &theme), Some(vec![]));
        // Row-count change: full rebuild required.
        let mut rows_c = rows_b.clone();
        rows_c.push(test_cells("d"));
        assert_eq!(diff_rows(&mut hashes, &rows_c, &theme), None);
    }

    /// Shape `rows` into a laid-out buffer (production path, headless).
    fn shape_buffer(
        font_system: &mut FontSystem,
        cache: &mut super::text::AdvanceCache,
        rows: &[Vec<Cell>],
    ) -> Buffer {
        let font = crate::config::FontConfig::default();
        let (font_size, line_height, _) = scaled_metrics(16.0, 1.0, &font);
        let metrics = Metrics::new(font_size, line_height);
        let mut buffer = Buffer::new(font_system, metrics);
        buffer.set_wrap(Wrap::None);
        buffer.set_size(Some(800.0), Some(600.0));
        buffer.lines.clear();
        for line in build_lines_for_text(font_system, cache, rows) {
            buffer.lines.push(line);
        }
        let n = buffer.lines.len();
        for i in 0..n {
            buffer.line_layout(font_system, i);
        }
        buffer
    }

    fn layout_fingerprint(buffer: &mut Buffer, font_system: &mut FontSystem) -> Vec<String> {
        (0..buffer.lines.len())
            .map(|i| format!("{:?}", buffer.line_layout(font_system, i)))
            .collect()
    }

    #[test]
    fn partial_relayout_matches_full_rebuild() {
        // Two consecutive frames where typing edited line 2 and toggled
        // bold on line 4: replacing + laying out only the diffed lines
        // must shape identically to a full rebuild.
        let rows_a: Vec<Vec<Cell>> = (0..6)
            .map(|r| test_cells(&format!("scrollback line {r} 0123456789")))
            .collect();
        let mut rows_b = rows_a.clone();
        rows_b[2] = test_cells("scrollback line 2 0123456789!");
        rows_b[4] = rows_a[4]
            .iter()
            .map(|c| Cell {
                bold: true,
                ..c.clone()
            })
            .collect();
        let mut font_system = FontSystem::new();
        let mut cache = super::text::AdvanceCache::new();
        let theme = Theme::default();
        // Partial path, mirroring `rebuild_buffer`: full build of A, then
        // single-line rebuilds for the diff to B.
        let mut partial = shape_buffer(&mut font_system, &mut cache, &rows_a);
        let mut hashes: Vec<u64> = rows_a
            .iter()
            .map(|row| super::text::row_text_hash(row, &theme))
            .collect();
        let changed = super::text::diff_rows(&mut hashes, &rows_b, &theme).expect("same row count");
        assert_eq!(changed, vec![2, 4]);
        let font = crate::config::FontConfig::default();
        let (font_size, line_height, cell_width) = scaled_metrics(16.0, 1.0, &font);
        let family = super::text::font_family(&font.family);
        let features = super::text::terminal_font_features();
        for i in changed {
            let line = {
                let mut ctx = super::text::NormCtx {
                    cell_width,
                    font_size,
                    line_height,
                    family,
                    features: features.clone(),
                    font_system: &mut font_system,
                    cache: &mut cache,
                };
                super::text::build_buffer_line(&rows_b[i], &theme, &mut ctx)
            };
            partial.lines[i] = line;
            partial.line_layout(&mut font_system, i);
        }
        // Fresh full build of B.
        let mut full = shape_buffer(&mut font_system, &mut cache, &rows_b);
        assert_eq!(
            layout_fingerprint(&mut partial, &mut font_system),
            layout_fingerprint(&mut full, &mut font_system),
        );
    }

    #[test]
    fn slow_log_cooldown_suppresses_repeats() {
        use std::time::{Duration, Instant};
        let mut last = None;
        let t0 = Instant::now();
        // First slow frame logs.
        assert!(slow_log_due(&mut last, t0));
        // Immediate repeats are suppressed.
        assert!(!slow_log_due(&mut last, t0));
        assert!(!slow_log_due(&mut last, t0 + Duration::from_secs(1)));
        // After the cooldown a slow frame logs again.
        assert!(slow_log_due(&mut last, t0 + Duration::from_secs(2)));
    }

    #[test]
    fn present_mode_prefers_mailbox_with_fallback() {
        assert_eq!(
            pick_present_mode(&[wgpu::PresentMode::Fifo, wgpu::PresentMode::Mailbox]),
            wgpu::PresentMode::Mailbox
        );
        assert_eq!(
            pick_present_mode(&[wgpu::PresentMode::Fifo]),
            wgpu::PresentMode::AutoVsync
        );
        assert_eq!(pick_present_mode(&[]), wgpu::PresentMode::AutoVsync);
    }

    #[test]
    fn terminal_ime_reasserted_after_egui_text_focus_closes() {
        // Startup: the terminal takes IME.
        assert_eq!(terminal_ime_step(false, false, false), (true, true));
        // Steady state: no repeated `set_ime_allowed(true)` calls.
        assert_eq!(terminal_ime_step(false, false, true), (false, true));
        // Find bar / settings field focused: egui owns IME; re-arm the
        // terminal hand-off.
        assert_eq!(terminal_ime_step(false, true, true), (false, false));
        // Field closed: egui has just disabled IME. The terminal must take
        // it back or dead-key quotes stop working for the rest of the
        // session (the reported Ctrl+F -> close -> broken quotes bug).
        assert_eq!(terminal_ime_step(false, false, false), (true, true));
        // The settings panel does the same hand-off, even with no focused
        // field, and closing it re-asserts terminal IME.
        assert_eq!(terminal_ime_step(true, false, true), (false, false));
        assert_eq!(terminal_ime_step(false, false, false), (true, true));
    }

    #[test]
    fn scaled_metrics_follow_scale_factor() {
        use crate::config::FontConfig;
        let font = FontConfig::default();
        let (font_1x, line_1x, cell_1x) = scaled_metrics(16.0, 1.0, &font);
        let (font_2x, line_2x, cell_2x) = scaled_metrics(16.0, 2.0, &font);
        assert_eq!(font_1x, 16.0);
        assert_eq!(font_2x, 32.0);
        assert_eq!(line_2x, line_1x * 2.0);
        assert_eq!(cell_2x, cell_1x * 2.0);
    }

    #[test]
    fn clamp_surface_size_caps_at_limit() {
        assert_eq!(clamp_surface_size(2204, 1200, 2048), (2048, 1200));
        assert_eq!(clamp_surface_size(800, 600, 2048), (800, 600));
        assert_eq!(clamp_surface_size(0, 0, 2048), (1, 1));
    }

    #[test]
    fn fullscreen_surface_shrinks_one_pixel_on_macos() {
        // Windowed drawables are never display-sized: untouched everywhere.
        assert_eq!(shrink_fullscreen_surface(2560, 1600, false), (2560, 1600));
        // Fullscreen: one column cropped on macOS, untouched elsewhere.
        let (w, h) = shrink_fullscreen_surface(2560, 1600, true);
        #[cfg(target_os = "macos")]
        assert_eq!((w, h), (2559, 1600));
        #[cfg(not(target_os = "macos"))]
        assert_eq!((w, h), (2560, 1600));
        // Never shrink below a usable surface.
        assert_eq!(shrink_fullscreen_surface(1, 1, true), (1, 1));
    }

    #[test]
    fn fixed_cell_normalizes_spinner_frames() {
        // OpenCode-style loading bar: dots vs full squares must occupy the
        // same columns so trailing text doesn't jitter left/right.
        // Note: `\u{2588}` (full block) is rect-painted + shaped as a space (see
        // `blocks.rs`), and trailing spaces trim, so lone blocks collapse;
        // they are covered via the suffixed case below instead.
        let frames = [
            "...",
            "\u{00b7}\u{00b7}\u{00b7}",
            "\u{25a0}\u{25a0}\u{25a0}",
            "\u{25cf}\u{25cf}\u{25cf}",
            "\u{280b}\u{280b}\u{280b}",
        ];
        let mut widths = Vec::new();
        let mut cells = 0.0;
        for f in frames {
            let (w, cell) = production_width_for_text(f);
            widths.push(w);
            cells = cell;
        }
        for w in &widths {
            assert!(
                (*w - 3.0 * cells).abs() < 0.5,
                "frame width {w} != 3 cells ({cells})"
            );
        }
        let first = widths[0];
        for w in &widths[1..] {
            assert!(
                (*w - first).abs() < 0.5,
                "spinner frames differ: {first} vs {w}"
            );
        }
        // Suffix stability: the same trailing text after different prefixes
        // must start at the same x (i.e. total widths match).
        let (a, cell) = production_width_for_text("\u{00b7}\u{00b7}\u{00b7}hi");
        let (b, _) = production_width_for_text("\u{25a0}\u{25a0}\u{25a0}hi");
        let (c, _) = production_width_for_text("\u{2588}\u{2588}\u{2588}hi");
        assert!(
            (a - b).abs() < 0.5,
            "suffix shifts with spinner frame: {a} vs {b}"
        );
        assert!(
            (a - c).abs() < 0.5,
            "suffix shifts with block frame: {a} vs {c}"
        );
        assert!(
            (a - 5.0 * cell).abs() < 0.5,
            "row width {a} != 5 cells ({cell})"
        );
    }

    #[test]
    fn fixed_cell_keeps_wide_cells_double() {
        // `\u{3042}` (Hiragana, wide) uses a vector fallback with finite advances.
        // (`\u{4e2d}` hits macOS `GB18030Bitmap`, whose advances shape to inf --
        // a pre-existing font issue outside this fix.)
        let lead = Cell {
            ch: '\u{3042}',
            extra: None,
            width: 2,
            ..Default::default()
        };
        let cont = Cell {
            ch: ' ',
            extra: None,
            width: 0,
            ..Default::default()
        };
        let rows = vec![vec![lead, cont]];
        let (w, cell) = production_width_for_rows(&rows);
        assert!(
            (w - 2.0 * cell).abs() < 0.5,
            "wide cell width {w} != 2 cells ({cell})"
        );
    }

    #[test]
    fn fixed_cell_disables_ligatures_across_columns() {
        // `...` must stay three cells, never ligate to a single ellipsis.
        let (w, cell) = production_width_for_text("...");
        assert!(
            (w - 3.0 * cell).abs() < 0.5,
            "ligature collapsed columns: {w} != 3 cells ({cell})"
        );
        let mut font_system = FontSystem::new();
        let mut cache = super::text::AdvanceCache::new();
        let rows = vec![test_cells("...")];
        let lines = build_lines_for_text(&mut font_system, &mut cache, &rows);
        assert_eq!(lines[0].text(), "...");
    }
}
