//! Application state + event dispatch (split from `main.rs` god function).
//!
//! `App` owns the window, renderer, terminal, and PTY session.
//! Per-event bodies live in submodules; this file only holds state,
//! construction, and re-exports.

pub mod clipboard;
pub mod confirm;
pub mod geometry;
pub mod keyboard;
pub mod links;
pub mod logs;
pub mod menu;
pub mod mouse;
pub mod panes;
pub mod persistence;
pub mod pty_io;
pub mod redraw;
pub mod scheduling;
pub mod search;
pub mod selection_view;
pub mod session;
pub mod settings;
pub mod tab;
pub mod tab_hover;
pub mod update;
pub mod whatsnew;

pub use geometry::compute_grid_size;
pub use geometry::is_fullscreen_like;
pub use logs::LogsPanel;
pub use panes::PaneSnapshot;
pub use settings::{AppStartup, SettingsPanel};
pub use tab::Tab;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use winit::keyboard::ModifiersState;
use winit::window::Window;

use crate::config::Config;
use crate::logbuf::LogBuffer;
use crate::renderer::Renderer;
use crate::theme::Theme;

#[derive(Debug)]
pub enum UserEvent {
    PtyAvailable,
    #[cfg(target_os = "macos")]
    MenuEvent {
        event: muda::MenuEvent,
        key_repeat: bool,
    },
    /// A record landed in the in-app log ring (only sent while the log
    /// panel is open, see [`crate::logging::set_wake_enabled`]).
    LogAvailable,
    ConfigSaveAvailable,
    /// An update job queued a message on the controller's channel (sent
    /// through the shared proxy `Arc`, see [`App::update_wake`]).
    UpdateWorker,
    /// macOS AppKit `applicationShouldTerminate:` (Dock Quit / `Cmd+Tab → Q`)
    /// deferred to the event loop so the close-confirmation modal can run in
    /// normal run-loop mode.
    #[cfg(target_os = "macos")]
    TerminateRequested,
}

pub struct App {
    pub(crate) window: Option<Arc<Window>>,
    pub(crate) renderer: Option<Renderer>,
    pub(crate) tabs: Vec<Tab>,
    pub(crate) active: usize,
    pub(crate) next_tab_id: u64,
    pub(crate) pty_schedule: scheduling::DrainSchedule,
    pub(crate) output_presentation: scheduling::OutputPresentation,
    pub(crate) last_slow_drain: Option<Instant>,
    /// The app's single event-loop proxy. Clone the `Arc`, never the proxy:
    /// on macOS each winit `EventLoopProxy` clone registers a run-loop source
    /// that is never removed and wakes the loop.
    pub(crate) proxy: Option<Arc<winit::event_loop::EventLoopProxy<UserEvent>>>,
    pub(crate) theme: Theme,
    pub(crate) config: Config,
    /// Session-only logical font size override from zoom shortcuts/menu
    /// (`None` = use `config.font.size`). Never saved to `config.toml`; reset
    /// by `Cmd/Ctrl+0` or by editing `[font] size` in Settings.
    pub(crate) font_size_override: Option<f32>,
    pub(crate) modifiers: ModifiersState,
    pub(crate) cursor_visible: bool,
    pub(crate) last_blink: Instant,
    /// Window keyboard focus. Unfocused windows never blink and draw a
    /// steady cursor (a hollow block for the block shape).
    pub(crate) focused: bool,
    /// Last keyboard, IME or paste input, or regained focus: the start of
    /// `cursor.blink_timeout_ms`.
    pub(crate) last_input: Instant,
    /// Next egui frame or transient surface retry, if any; independent of
    /// whether the cursor needs a blink timer.
    pub(crate) egui_repaint_at: Option<Instant>,
    pub(crate) occluded: bool,
    pub(crate) zero_sized: bool,
    /// Work left after a bounded drain, independent of presentation.
    pub(crate) pty_pending: bool,
    pub(crate) pending_resize: Option<(u32, u32)>,
    pub(crate) pending_scale: Option<f32>,
    pub(crate) wheel_accum: f64,
    pub(crate) cursor_pos: Option<(f32, f32)>,
    /// Chrome under the pointer at its last motion event, see
    /// [`mouse::pointer_repaint`].
    pub(crate) chrome_hover: mouse::ChromeHover,
    /// Native pointer capture + pure drag preview state for the tab strip.
    pub(crate) tab_drag: crate::tabbar::TabDrag,
    /// Background-tab tray popover (list of parked tabs).
    pub(crate) bg_popover_open: bool,
    /// Open right-click context menu on a foreground tab, if any.
    pub(crate) tab_menu: Option<crate::tabbar::TabContextMenu>,
    /// Active close-confirmation modal waiting for the user to confirm or
    /// cancel a tab/window/app close.
    pub(crate) confirm_close: Option<confirm::ConfirmClose>,
    /// Chrome-style tab hover tooltip state machine and cached process stats.
    pub(crate) tab_hover: tab_hover::TabHoverState,
    /// Stable id of the last foreground tab the user viewed, so leaving a
    /// background peek (or parking the active tab) has a visible home.
    pub(crate) last_foreground_tab: Option<u64>,
    /// Stable id of the most recently parked/peeked background tab, for
    /// the quick-peek toggle.
    pub(crate) last_background_tab: Option<u64>,
    /// Multi-click chain for word/line select: last press time, view cell,
    /// and count (1 single, 2 word, 3 line). Separate from
    /// `last_titlebar_click` (macOS zoom).
    pub(crate) last_click: Option<mouse::ClickState>,
    /// Last single press on empty macOS titlebar chrome, for double-click
    /// zoom. Separate from grid `last_click` (cell-based word select).
    pub(crate) last_titlebar_click: Option<Instant>,
    pub(crate) mouse_pressed: u8,
    /// A divider drag between panes holds the pointer until release.
    pub(crate) pane_drag: Option<panes::PaneDrag>,
    /// Pane ratios changed (drag, key resize): resize terminals and PTYs on
    /// the next redraw, coalescing a burst of pointer moves like a window
    /// resize.
    pub(crate) pane_layout_dirty: bool,
    pub(crate) mouse_reported: Option<mouse::ReportedMouse>,
    pub(crate) last_mouse_report: Option<mouse::MotionState>,
    /// Last cursor icon pushed to the window (link hover changes it).
    pub(crate) cursor_icon: winit::window::CursorIcon,
    /// A left press opened a link: swallow the matching release so no
    /// spurious release reaches a mouse-reporting app.
    pub(crate) link_press: bool,
    /// Bumped when the link-hint modifier transitions released -> pressed,
    /// so freshly created/deleted local paths are re-probed without re-stat'ing
    /// on every pointer move while the modifier stays held.
    pub(crate) link_hint_generation: u64,
    /// Cached `$HOME` (no trailing slash) for `~/` path expansion.
    pub(crate) home_dir: Option<String>,
    /// Cached local hostname for `file://` and `OSC 7` local-host checks;
    /// refreshed when the link-hint modifier is pressed.
    pub(crate) local_host: Option<String>,
    pub(crate) clipboard: Option<arboard::Clipboard>,
    pub(crate) window_title: String,
    pub(crate) settings: SettingsPanel,
    pub(crate) config_saver: persistence::ConfigSaver,
    /// Session snapshot ownership + writer (inert unless `main` opens it).
    pub(crate) session: session::SessionState,
    /// A tab was spawned this run: an empty tab list at exit then means
    /// "every tab was closed", not "startup failed".
    pub(crate) spawned_any: bool,
    pub(crate) logs: LogsPanel,
    /// The open "What's new" window, if any (see [`whatsnew`]).
    pub(crate) whatsnew: Option<whatsnew::WhatsNewWindow>,
    /// Ring buffer for the log panel; the global logger also holds a clone.
    pub(crate) log_buffer: Arc<Mutex<LogBuffer>>,
    #[cfg(target_os = "macos")]
    pub(crate) menu: Option<crate::menu::NativeMenu>,
    /// Version-gated grid snapshots of the visible panes, keyed by pane ID:
    /// idle blink frames reuse the last clone instead of re-cloning
    /// `rows x cols` Cells every frame.
    pub(crate) snapshots: std::collections::HashMap<u64, PaneSnapshot>,
    /// Update checking, staging state, and the job channel; see
    /// [`update::UpdateController`].
    pub(crate) update: update::UpdateController,
}

impl App {
    pub fn new(
        proxy: Option<winit::event_loop::EventLoopProxy<UserEvent>>,
        theme: Theme,
        config: Config,
        startup: AppStartup,
        log_buffer: Arc<Mutex<LogBuffer>>,
    ) -> Self {
        let theme = theme.with_bold_is_bright(config.theme.bold_is_bright);
        let window_title = config.window.title.clone();
        // Pure path/env reads only: no job is spawned and no network is
        // touched until the event loop runs (housekeeping at the end of
        // `resumed`, checks from `about_to_wait`).
        let update = update::UpdateController::from_env(
            &config.update,
            Instant::now(),
            std::time::SystemTime::now(),
        );
        let mut settings = SettingsPanel::new(startup);
        settings.update_status = update.status_view();
        Self {
            window: None,
            renderer: None,
            tabs: Vec::new(),
            active: 0,
            next_tab_id: 0,
            pty_schedule: scheduling::DrainSchedule::default(),
            output_presentation: scheduling::OutputPresentation::default(),
            last_slow_drain: None,
            proxy: proxy.map(Arc::new),
            theme,
            config,
            font_size_override: None,
            modifiers: ModifiersState::empty(),
            cursor_visible: true,
            last_blink: Instant::now(),
            focused: false,
            last_input: Instant::now(),
            egui_repaint_at: None,
            occluded: false,
            zero_sized: false,
            pty_pending: false,
            pending_resize: None,
            pending_scale: None,
            wheel_accum: 0.0,
            cursor_pos: None,
            chrome_hover: mouse::ChromeHover::None,
            tab_drag: crate::tabbar::TabDrag::default(),
            bg_popover_open: false,
            tab_menu: None,
            confirm_close: None,
            tab_hover: tab_hover::TabHoverState::default(),
            last_foreground_tab: None,
            last_background_tab: None,
            last_click: None,
            last_titlebar_click: None,
            mouse_pressed: 0,
            pane_drag: None,
            pane_layout_dirty: false,
            mouse_reported: None,
            last_mouse_report: None,
            cursor_icon: winit::window::CursorIcon::Default,
            link_press: false,
            link_hint_generation: 0,
            home_dir: crate::procinfo::home(),
            local_host: crate::procinfo::hostname(),
            clipboard: None,
            window_title,
            settings,
            config_saver: persistence::ConfigSaver::default(),
            session: session::SessionState::default(),
            spawned_any: false,
            logs: LogsPanel::default(),
            whatsnew: None,
            log_buffer,
            #[cfg(target_os = "macos")]
            menu: None,
            snapshots: std::collections::HashMap::new(),
            update,
        }
    }

    /// Wake closure for the macOS AppKit termination hook, cloning only the
    /// shared proxy `Arc` (never the proxy itself).
    #[cfg(target_os = "macos")]
    pub(crate) fn terminate_wake(&self) -> Arc<dyn Fn() + Send + Sync> {
        let proxy = self.proxy.clone();
        Arc::new(move || {
            if let Some(p) = &proxy {
                let _ = p.send_event(UserEvent::TerminateRequested);
            }
        })
    }

    pub(crate) fn request_redraw(&self) {
        if let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
    }

    pub(crate) fn request_redraw_for(&self, metric: crate::perf::Metric) {
        if let Some(w) = self.window.as_ref() {
            crate::perf::add(metric, 1);
            w.request_redraw();
        }
    }

    /// Dismiss transient tab-strip chrome (drag preview, background popover,
    /// context menu, hover card) before opening a panel or modal.
    pub(crate) fn dismiss_transient_chrome(&mut self) {
        self.cancel_tab_drag();
        self.bg_popover_open = false;
        self.tab_menu = None;
        self.tab_hover.dismiss(false);
    }

    /// Dismiss transient chrome and surrender stale egui focus before opening
    /// or toggling the Settings panel.
    pub(crate) fn prepare_settings_open(&mut self) {
        self.dismiss_transient_chrome();
        if !self.settings.open
            && let Some(r) = self.renderer.as_mut()
        {
            r.surrender_egui_focus();
        }
    }

    pub(crate) fn visuals_suspended(&self) -> bool {
        self.occluded
            || self.zero_sized
            || self
                .window
                .as_ref()
                .is_some_and(|w| w.is_minimized() == Some(true))
    }

    /// Keyboard, IME or paste input: restart the cursor blink, visible phase
    /// first, and its inactivity timeout.
    pub(crate) fn note_input(&mut self) {
        let now = Instant::now();
        self.last_input = now;
        // Typing into the terminal dismisses any resting tab hover card so it
        // never obscures the top rows while the user works.
        self.dismiss_tab_hover(true);
        if scheduling::blink_restart(now, &mut self.last_blink, &mut self.cursor_visible) {
            self.request_redraw_for(crate::perf::Metric::RequestBlink);
        }
    }

    /// Persist the live config after a panel edit. Failures stay in the
    /// session with a panel toast; the next change retries.
    pub(crate) fn save_config_from_settings(&mut self) {
        self.config_saver.changed(Instant::now());
    }

    /// Successful input clears a stale backpressure notice. Only a key gets
    /// a latency stamp; paste is intentionally not treated as an echo probe.
    pub(crate) fn accept_input_feedback(&mut self, key: bool) {
        self.output_presentation.input();
        let cleared = self.active_tab_mut().is_some_and(|tab| {
            if key {
                tab.last_key_write = Some(Instant::now());
            }
            tab.input_notice.take().is_some()
        });
        if cleared {
            self.request_redraw();
        }
    }

    pub(crate) fn service_config_saves(&mut self, now: Instant, force: bool) {
        let proxy = &self.proxy;
        self.config_saver.dispatch(
            now,
            force,
            &self.config,
            self.settings.effective_save_path(),
            || {
                let proxy = proxy.clone();
                move || {
                    if let Some(p) = &proxy {
                        let _ = p.send_event(UserEvent::ConfigSaveAvailable);
                    }
                }
            },
        );
        if let Some(result) = self.config_saver.take_result() {
            self.report_config_save(result);
        }
    }

    pub(crate) fn finish_config_saves(&mut self) {
        self.service_config_saves(Instant::now(), true);
        if let Some(result) = self.config_saver.finish() {
            self.report_config_save(result);
        }
    }

    fn report_config_save(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => {
                log::debug!("saved config to {}", self.settings.config_path_label());
                self.settings.report_saved()
            }
            Err(e) => {
                let target = self.settings.config_path_label();
                log::warn!("failed to save config to {target}: {e:#}");
                self.settings.report_error(format!("save failed: {e:#}"));
            }
        }
    }

    /// Current logical font size: the session-only zoom override when zoomed,
    /// else `config.font.size`.
    pub(crate) fn effective_font_size(&self) -> f32 {
        self.font_size_override.unwrap_or(self.config.font.size)
    }

    /// True while a session-only zoom override differs from `config.font.size`.
    pub(crate) fn is_zoomed(&self) -> bool {
        self.font_size_override.is_some()
    }

    pub(crate) fn can_zoom_in(&self) -> bool {
        self.effective_font_size() + 1e-4 < crate::config::MAX_FONT_SIZE
    }

    pub(crate) fn can_zoom_out(&self) -> bool {
        self.effective_font_size() - 1e-4 > crate::config::MIN_FONT_SIZE
    }

    /// Increase the session-only font size by one step, clamped to `MAX_FONT_SIZE`.
    pub(crate) fn zoom_in(&mut self) -> bool {
        if !self.can_zoom_in() {
            return false;
        }
        let next = (self.effective_font_size() + crate::config::FONT_ZOOM_STEP)
            .min(crate::config::MAX_FONT_SIZE);
        self.set_zoom_size(next)
    }

    /// Decrease the session-only font size by one step, clamped to `MIN_FONT_SIZE`.
    pub(crate) fn zoom_out(&mut self) -> bool {
        if !self.can_zoom_out() {
            return false;
        }
        let next = (self.effective_font_size() - crate::config::FONT_ZOOM_STEP)
            .max(crate::config::MIN_FONT_SIZE);
        self.set_zoom_size(next)
    }

    /// Restore the configured `[font] size` for this session.
    pub(crate) fn zoom_reset(&mut self) -> bool {
        if self.font_size_override.take().is_none() {
            return false;
        }
        self.apply_zoom_change();
        true
    }

    pub(crate) fn apply_zoom(&mut self, action: crate::input::ZoomAction) -> bool {
        match action {
            crate::input::ZoomAction::In => self.zoom_in(),
            crate::input::ZoomAction::Out => self.zoom_out(),
            crate::input::ZoomAction::Reset => self.zoom_reset(),
        }
    }

    fn set_zoom_size(&mut self, next: f32) -> bool {
        let cur = self.effective_font_size();
        if (next - cur).abs() < 1e-4 {
            return false;
        }
        // Stepping back onto the configured baseline clears the override cleanly
        // so Actual Size disables and no float drift accumulates.
        if (next - self.config.font.size).abs() < 1e-4 {
            self.font_size_override = None;
        } else {
            self.font_size_override = Some(next);
        }
        self.apply_zoom_change();
        true
    }

    fn apply_zoom_change(&mut self) {
        let size = self.effective_font_size();
        if let Some(r) = self.renderer.as_mut() {
            r.set_base_font_size(size);
        }
        self.sync_tab_sizes();
        self.reconcile_tab_menu();
        self.reconcile_tab_hover();
        self.sync_menu(false);
        self.request_redraw();
    }

    /// Route a settings diff to the live session (theme/font/window/
    /// terminal/chrome). Shell/cwd/term intentionally only affect new tabs.
    pub(crate) fn apply_settings_changes(&mut self, old: &Config) {
        let actions = settings::diff_actions(old, &self.config);
        if !actions.any {
            return;
        }
        if (old.font.size - self.config.font.size).abs() >= f32::EPSILON {
            self.font_size_override = None;
        }
        if old.session != self.config.session {
            self.session_changed();
        }
        #[cfg(target_os = "macos")]
        if old.window.confirm_close != self.config.window.confirm_close {
            crate::platform::terminate::set_mode(self.config.window.confirm_close_mode());
        }
        // Model-only: the renderer and its shaping caches are untouched.
        if actions.update {
            self.update_settings_changed(&old.update, Instant::now());
        }
        // Theme name edits are skipped live while a CLI --theme owns the
        // session; `bold_is_bright` applies live either way.
        let live_theme_name =
            old.theme.name != self.config.theme.name && self.settings.cli_theme_override.is_none();
        let live_bold_is_bright = old.theme.bold_is_bright != self.config.theme.bold_is_bright;
        let live_theme = live_theme_name || live_bold_is_bright;
        if live_theme || actions.terminal {
            let theme = if live_theme {
                let base = if live_theme_name {
                    crate::theme::Theme::from_name(&self.config.theme.name).unwrap_or(self.theme)
                } else {
                    self.theme
                };
                base.with_bold_is_bright(self.config.theme.bold_is_bright)
            } else {
                self.theme
            };
            if live_theme {
                self.theme = theme;
            }
            for pane in self.tabs.iter_mut().flat_map(|tab| tab.panes.iter_mut()) {
                if actions.terminal {
                    let dropped = pane.terminal.grid().history_dropped();
                    pane.terminal.apply_config(theme, &self.config);
                    let evicted = pane
                        .terminal
                        .grid()
                        .history_dropped()
                        .saturating_sub(dropped) as usize;
                    pane.rebase_selection(evicted);
                    pane.pty.apply_terminal_config(&self.config.terminal);
                } else {
                    pane.terminal.set_theme(theme);
                }
            }
        }
        let prompt_indicators_changed =
            old.terminal.prompt_indicators != self.config.terminal.prompt_indicators;
        if actions.theme || actions.font || actions.chrome || prompt_indicators_changed {
            let effective_font_size = self.effective_font_size();
            if let Some(r) = self.renderer.as_mut() {
                if live_theme {
                    r.set_theme(self.theme);
                }
                r.apply_config(&self.config, effective_font_size);
            }
        }
        if actions.font
            || actions.terminal
            || old.tabbar.height != self.config.tabbar.height
            || actions.panes
        {
            self.sync_tab_sizes();
            self.reconcile_tab_menu();
            self.reconcile_tab_hover();
        }
        if !self.config.tabbar.hover_tooltip {
            self.tab_hover.dismiss(false);
        }
        if actions.window_size {
            let (w, h) = (self.config.window.width, self.config.window.height);
            if let Some(window) = self.window.as_ref() {
                use winit::dpi::LogicalSize;
                let _ = window.request_inner_size(LogicalSize::new(w, h));
            }
        }
        // Log filter + ring size apply to subsequent records immediately;
        // the redraw at the end of this function repaints an open panel.
        // Rejected filters (mid-typing) keep the previous one and are
        // surfaced in the panel header, not logged per keystroke.
        if actions.log {
            let _ = crate::logging::set_record_filter(&self.config.log.filter_string());
            self.log_buffer
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .set_capacity(self.config.log.buffer_lines);
        }
        if actions.chrome {
            self.rebuild_menu_if_shortcuts_changed();
        }
        self.sync_window_title();
        self.sync_menu(false);
        self.request_redraw();
    }
}
