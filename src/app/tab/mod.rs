//! Tab model: each tab owns a split tree of panes, and each pane owns a
//! terminal + PTY plus its per-view state (see [`Pane`]).
//!
//! `App` holds `tabs: Vec<Tab>` and an `active` index; the renderer,
//! window, clipboard, and blink state stay shared. Tab management
//! (spawn/switch/close/reorder) lives in [`lifecycle`] so `keyboard` /
//! `pty_io` / `redraw` stay thin.

mod label;
mod lifecycle;
mod model;
#[cfg(test)]
mod tests;

pub use label::{bar_height_points, prompt_gutter_px, tab_bar_px, term_height_px, term_width_px};
pub use model::{Pane, Tab};

pub(crate) use label::{active_after_removals, job_is_running, tab_is_seen};
