//! xterm mouse reporting: held-button bookkeeping, press/release and motion reports.

use winit::event::MouseButton;

use crate::app::App;
use crate::grid::MouseMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MotionState {
    pub(super) tab: u64,
    pub(super) cell: (usize, usize),
    pub(super) button: Option<u8>,
    pub(super) modifiers: winit::keyboard::ModifiersState,
    pub(super) mode: MouseMode,
    pub(super) sgr: bool,
}

/// PTY-reported mouse buttons currently held on a specific tab, plus the last
/// grid cell reported for them (fallback when the release lands outside the
/// grid).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReportedMouse {
    pub(super) tab: u64,
    pub(super) buttons: u8,
    pub(super) last_cell: (usize, usize),
}

impl App {
    /// Active tab's mouse-reporting state, ignoring the `Shift` override.
    /// Used so an already-reported PTY drag/release still finishes cleanly if
    /// `Shift` is pressed before release.
    pub(super) fn active_mouse_report_state(&self) -> Option<(MouseMode, bool)> {
        let tab = self.active_tab()?;
        let mode = tab.terminal.mouse_mode();
        if !mode.enabled() {
            return None;
        }
        Some((mode, tab.terminal.mouse_sgr()))
    }

    /// Active mouse-reporting state, or `None` for local handling.
    /// `Shift` held forces local selection/scroll (override).
    pub(super) fn mouse_report_state(&self) -> Option<(MouseMode, bool)> {
        if self.modifiers.shift_key() {
            return None;
        }
        self.active_mouse_report_state()
    }

    /// Lowest held button (`0=left, 1=middle, 2=right`) among presses that were
    /// actually reported to the active tab's PTY.
    pub(super) fn reported_button_base(&self) -> Option<u8> {
        let active_id = self.active_tab()?.id;
        let reported = self.mouse_reported.filter(|r| r.tab == active_id)?;
        let buttons = reported.buttons & 0b111;
        (buttons != 0).then(|| buttons.trailing_zeros() as u8)
    }

    pub(super) fn record_reported_press(&mut self, tab: u64, bit: u8, cell: (usize, usize)) {
        match self.mouse_reported.as_mut() {
            Some(reported) if reported.tab == tab => {
                reported.buttons |= bit;
                reported.last_cell = cell;
            }
            _ => {
                self.mouse_reported = Some(ReportedMouse {
                    tab,
                    buttons: bit,
                    last_cell: cell,
                });
            }
        }
    }

    pub(super) fn clear_reported_button(&mut self, bit: u8) {
        if let Some(reported) = self.mouse_reported.as_mut() {
            reported.buttons &= !bit;
            if reported.buttons == 0 {
                self.mouse_reported = None;
            }
        }
    }

    /// Clear `bit` from the active tab's reported press set and return its last
    /// reported cell when that button was actually reported on this tab.
    pub(super) fn take_reported_release(&mut self, bit: u8) -> Option<(usize, usize)> {
        let active_id = self.active_tab().map(|t| t.id);
        let reported = self.mouse_reported.as_mut()?;
        if Some(reported.tab) != active_id {
            self.mouse_reported = None;
            return None;
        }
        if reported.buttons & bit == 0 {
            return None;
        }
        let last_cell = reported.last_cell;
        reported.buttons &= !bit;
        if reported.buttons == 0 {
            self.mouse_reported = None;
        }
        Some(last_cell)
    }

    pub(super) fn send_to_active_pty(&self, bytes: Option<Vec<u8>>) -> bool {
        if let (Some(data), Some(tab)) = (bytes, self.active_tab()) {
            tab.pty.write(data)
        } else {
            false
        }
    }

    pub(super) fn motion_state(
        &self,
        tab: u64,
        cell: (usize, usize),
        button: Option<u8>,
        mode: MouseMode,
        sgr: bool,
    ) -> MotionState {
        MotionState {
            tab,
            cell,
            button,
            modifiers: self.modifiers,
            mode,
            sgr,
        }
    }

    /// Seed motion deduplication at `cell` when the active mode reports motion
    /// for the currently held button set.
    pub(super) fn seed_motion_report(&mut self, cell: (usize, usize), mode: MouseMode, sgr: bool) {
        let Some(tab_id) = self.active_tab().map(|t| t.id) else {
            return;
        };
        let button = self.reported_button_base();
        if mode.reports_motion(button.is_some()) {
            self.last_mouse_report = Some(self.motion_state(tab_id, cell, button, mode, sgr));
        }
    }

    /// Forward pointer motion to the active PTY when mouse reporting owns it.
    /// Returns `true` when mouse reporting handled (or suppressed) the motion
    /// so local selection does not also run. Split from [`Self::on_cursor_moved`]
    /// so motion/dedup rules are testable without a renderer.
    pub(super) fn route_mouse_motion_at(&mut self, cell: Option<(usize, usize)>) -> bool {
        // An in-progress local selection (e.g. started with Shift held) owns
        // motion until release, even if Shift is released mid-drag.
        if self.active_tab().is_some_and(|t| t.selecting) {
            self.last_mouse_report = None;
            return false;
        }
        let held_base = self.reported_button_base();
        let report_state = if held_base.is_some() {
            self.active_mouse_report_state()
        } else {
            self.mouse_report_state()
        };
        let Some((mode, sgr)) = report_state else {
            self.last_mouse_report = None;
            return false;
        };
        let button_held = held_base.is_some();
        if !mode.reports_motion(button_held) {
            self.last_mouse_report = None;
            return true;
        }
        let Some((col, view_row)) = cell else {
            return true;
        };
        let tab_id = self.active_tab().unwrap().id;
        let state = self.motion_state(tab_id, (col, view_row), held_base, mode, sgr);
        if self.last_mouse_report == Some(state) {
            return true;
        }
        let bytes = match held_base {
            Some(base) => {
                crate::input::encode_mouse_drag(base, col, view_row, &self.modifiers, sgr)
            }
            None => crate::input::encode_mouse_hover(col, view_row, &self.modifiers, sgr),
        };
        if self.send_to_active_pty(bytes) {
            self.last_mouse_report = Some(state);
            if let Some(reported) = self.mouse_reported.as_mut()
                && reported.tab == tab_id
            {
                reported.last_cell = (col, view_row);
            }
        }
        true
    }

    /// Report a grid press to the active PTY when mouse reporting is active.
    /// Returns `true` when mouse reporting owns the press (suppressing local
    /// selection even if the press landed outside any cell).
    pub(super) fn report_mouse_press(
        &mut self,
        button: MouseButton,
        cell: Option<(usize, usize)>,
    ) -> bool {
        let Some((mode, sgr)) = self.mouse_report_state() else {
            return false;
        };
        let Some((col, view_row)) = cell else {
            return true;
        };
        let bytes = crate::input::encode_mouse_press(button, col, view_row, &self.modifiers, sgr);
        if self.send_to_active_pty(bytes) {
            let tab_id = self.active_tab().unwrap().id;
            if let Some(bit) = crate::input::mouse_button_bit(button) {
                self.record_reported_press(tab_id, bit, (col, view_row));
            }
            // Seed motion deduplication at the press cell so
            // subpixel jitter during a click does not emit a
            // spurious same-cell drag before leaving the cell.
            self.seed_motion_report((col, view_row), mode, sgr);
        }
        true
    }

    pub(super) fn report_mouse_release(&mut self, button: MouseButton, cell: (usize, usize)) {
        let Some((mode, sgr)) = self.active_mouse_report_state() else {
            return;
        };
        let (col, view_row) = cell;
        let bytes = crate::input::encode_mouse_release(button, col, view_row, &self.modifiers, sgr);
        if self.send_to_active_pty(bytes) {
            self.seed_motion_report((col, view_row), mode, sgr);
        }
    }
}
