//! Pane geometry: how a tab's split tree maps onto the window.
//!
//! The tab-bar-free terminal area is handed to [`crate::panes::PaneTree`],
//! which returns one device-pixel rectangle per visible pane. Each rectangle
//! (minus the per-pane prompt gutter) becomes that pane's grid through the
//! shared [`super::compute_grid_size`] clamp, so window, grid, and PTY limits
//! agree for every pane exactly as they did for a whole tab.
use crate::config::{PanesConfig, TabbarConfig, TerminalConfig};
use crate::panes::{Axis, Direction, Layout, MinSize, PaneTree, Rect};

use super::App;
use super::tab::{Pane, Tab, prompt_gutter_px, tab_bar_px, term_height_px, term_width_px};

/// Version-gated copy of one pane's visible rows, so idle (blink) frames
/// reuse the last clone and a scroll only copies rows whose identity moved.
pub struct PaneSnapshot {
    pub(crate) version: u64,
    pub(crate) rows: Vec<Vec<crate::grid::Cell>>,
    /// Identity of each copied row (see `Row::identity`).
    keys: Vec<(u64, u64, u64)>,
}

impl Default for PaneSnapshot {
    fn default() -> Self {
        Self {
            version: u64::MAX,
            rows: Vec::new(),
            keys: Vec::new(),
        }
    }
}

impl PaneSnapshot {
    /// Bring the copy up to date with `grid` when its version moved.
    pub(crate) fn refresh(&mut self, grid: &crate::grid::Grid) {
        if self.version == grid.version {
            return;
        }
        let _timing = crate::perf::measure(crate::perf::Metric::Snapshot);
        let rows = grid.view_rows();
        self.rows.resize_with(rows.len(), Vec::new);
        self.keys.truncate(rows.len());
        for (i, row) in rows.iter().enumerate() {
            let key = row.identity();
            if self.keys.get(i) == Some(&key) {
                continue;
            }
            row.copy_into(&mut self.rows[i]);
            crate::perf::add(crate::perf::Metric::SnapshotCells, row.len());
            if i < self.keys.len() {
                self.keys[i] = key;
            } else {
                self.keys.push(key);
            }
        }
        self.version = grid.version;
    }
}

impl App {
    /// Whether the displayed tab has more than one pane.
    pub(crate) fn active_tab_is_split(&self) -> bool {
        self.tabs
            .get(self.active)
            .is_some_and(|t| t.panes.len() > 1)
    }

    /// Layout of the active tab's visible panes at the current window size,
    /// or `None` before the window and renderer exist.
    pub(crate) fn visible_layout(&self) -> Option<Layout> {
        let tab = self.tabs.get(self.active)?;
        let geo = self.pane_geometry()?;
        Some(geo.layout(tab))
    }

    /// The pane under physical pixel `(x, y)` in the displayed tab, with its
    /// rectangle. Hidden (zoomed-away) panes and dividers are not hit.
    pub(crate) fn pane_under(&self, x: f32, y: f32) -> Option<(u64, Rect)> {
        let layout = self.visible_layout()?;
        let id = layout.pane_at(x, y)?;
        Some((id, layout.rect_of(id)?))
    }

    /// Rectangle and grid size of the pane pointer input currently acts on:
    /// the focused pane, or the hovered one inside [`Self::with_pointer_target`].
    pub(crate) fn target_pane_geometry(&self) -> Option<(Rect, (usize, usize))> {
        let tab = self.tabs.get(self.active)?;
        let id = tab.input_target.unwrap_or_else(|| tab.tree.focus());
        let rect = self.visible_layout()?.rect_of(id)?;
        let pane = tab.pane(id)?;
        Some((rect, (pane.terminal.cols(), pane.terminal.rows())))
    }

    /// Run `f` with pointer input aimed at the pane under `(x, y)` instead of
    /// the focused one (wheel scrolling must not steal focus). The target is
    /// always cleared again, so it never outlives the handler.
    pub(crate) fn with_pointer_target<R>(
        &mut self,
        x: f32,
        y: f32,
        f: impl FnOnce(&mut App) -> R,
    ) -> R {
        let hovered = self.pane_under(x, y).map(|(id, _)| id);
        let tab = self.tabs.get_mut(self.active);
        let aimed = match (tab, hovered) {
            (Some(tab), Some(id)) if id != tab.tree.focus() && tab.pane(id).is_some() => {
                tab.input_target = Some(id);
                true
            }
            _ => false,
        };
        let result = f(self);
        if aimed && let Some(tab) = self.tabs.get_mut(self.active) {
            tab.input_target = None;
        }
        result
    }

    /// Divider under physical `(x, y)` of the displayed tab, with a few
    /// pixels of slop so a thin divider stays easy to grab.
    pub(crate) fn divider_under(&self, x: f32, y: f32) -> Option<crate::panes::Divider> {
        let scale = self.renderer.as_ref()?.scale_factor().max(1.0);
        self.visible_layout()?.divider_at(x, y, 2.0 * scale)
    }

    /// Start a divider drag when the pointer is on one. Returns whether the
    /// press was consumed.
    pub(crate) fn begin_pane_drag(&mut self) -> bool {
        if self.confirm_close.is_some()
            || self.settings.open
            || self.logs.open
            || self.whatsnew.is_some()
        {
            return false;
        }
        let Some((x, y)) = self.cursor_pos else {
            return false;
        };
        let Some(divider) = self.divider_under(x, y) else {
            return false;
        };
        let Some(tab) = self.tabs.get(self.active) else {
            return false;
        };
        self.pane_drag = Some(PaneDrag {
            tab: tab.id,
            divider: divider.id,
            axis: divider.axis,
            panes: tab.panes.len(),
        });
        self.mouse_reported = None;
        self.last_mouse_report = None;
        true
    }

    /// Move the held divider to the pointer. Ratios change immediately;
    /// terminals and PTYs resize with the next frame.
    pub(crate) fn drag_pane_divider(&mut self, x: f32, y: f32) {
        let Some(drag) = self.pane_drag else {
            return;
        };
        let Some(geo) = self.pane_geometry() else {
            self.pane_drag = None;
            return;
        };
        let (area, divider, min) = (geo.area, geo.divider, geo.min);
        let still_valid = self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.id == drag.tab && tab.panes.len() == drag.panes);
        if !still_valid {
            self.pane_drag = None;
            return;
        }
        let along = match drag.axis {
            Axis::Columns => x,
            Axis::Rows => y,
        };
        let target = drag_target(along, divider);
        if let Some(tab) = self.tabs.get_mut(self.active)
            && tab
                .tree
                .drag_divider(drag.divider, target, area, divider, min)
        {
            self.pane_layout_dirty = true;
            self.request_redraw();
        }
    }

    /// Release the held divider and settle sizes. Returns whether a drag was
    /// in progress (the release is then consumed).
    pub(crate) fn end_pane_drag(&mut self) -> bool {
        if self.pane_drag.take().is_none() {
            return false;
        }
        self.pane_layout_dirty = false;
        self.after_layout_change(false);
        true
    }

    /// Focus the pane under `(x, y)` (a press on it). Returns whether focus
    /// moved.
    pub(crate) fn focus_pane_under(&mut self, x: f32, y: f32) -> bool {
        let Some((id, _)) = self.pane_under(x, y) else {
            return false;
        };
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return false;
        };
        if tab.tree.focus() == id || !tab.tree.set_focus(id) {
            return false;
        }
        tab.pane_focused(id);
        self.after_layout_change(true);
        true
    }

    /// Geometry for the current window, scale, and cell metrics.
    pub(crate) fn pane_geometry(&self) -> Option<PaneGeometry<'_>> {
        let (window, renderer) = (self.window.as_ref()?, self.renderer.as_ref()?);
        let size = window.inner_size();
        Some(PaneGeometry::new(
            (size.width.max(1), size.height.max(1)),
            renderer.scale_factor(),
            self.tabs.len(),
            (renderer.cell_width, renderer.line_height),
            (
                &self.config.tabbar,
                &self.config.terminal,
                &self.config.panes,
            ),
        ))
    }
}

/// A divider drag in progress: which divider of which tab's tree, and the
/// pane count it started with (a pane closing mid-drag renumbers dividers, so
/// the drag ends instead of grabbing a different one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PaneDrag {
    pub(crate) tab: u64,
    pub(crate) divider: usize,
    pub(crate) axis: Axis,
    pub(crate) panes: usize,
}

/// Where the first child should end so the divider strip is centred on the
/// pointer coordinate `pointer` along its axis.
pub(crate) fn drag_target(pointer: f32, divider: u32) -> f32 {
    pointer - divider as f32 / 2.0
}

/// Plan splitting `target` along `axis`: the tree after the split and the new
/// pane's rectangle, or `None` when either half would drop below the minimum
/// pane size, the tab is at its pane cap, or `target` is unknown. Zoom is
/// left first, so the plan is made against the full layout.
pub(crate) fn plan_split(
    tree: &PaneTree,
    target: u64,
    axis: Axis,
    new_id: u64,
    geometry: (Rect, u32, MinSize),
) -> Option<(PaneTree, Rect)> {
    let (area, divider, min) = geometry;
    let mut probe = tree.clone();
    probe.clear_zoom();
    let rect = probe.layout_all(area, divider, min).rect_of(target)?;
    let fits = match axis {
        Axis::Columns => rect.w >= min.w.saturating_mul(2).saturating_add(divider),
        Axis::Rows => rect.h >= min.h.saturating_mul(2).saturating_add(divider),
    };
    if !fits || !probe.split(target, axis, new_id) {
        return None;
    }
    let new_rect = probe.layout_all(area, divider, min).rect_of(new_id)?;
    Some((probe, new_rect))
}

impl App {
    /// Working directory for a new split's shell: the focused pane's own,
    /// when `[panes] inherit_cwd` is on and the directory still exists.
    fn split_cwd(&self, tab: &Tab) -> Option<String> {
        if !self.config.panes.inherit_cwd {
            return None;
        }
        tab.local_cwd(self.local_host.as_deref())
            .or_else(|| tab.shell_cwd())
            .filter(|dir| std::path::Path::new(dir).is_dir())
            .map(str::to_string)
    }

    /// Split the focused pane of the displayed tab. The new pane starts a
    /// shell, takes focus, and the old pane keeps its scrollback and cwd.
    /// Returns whether a pane was created (not when the pane is too small,
    /// the tab is at its pane cap, or the shell failed to spawn).
    pub(crate) fn split_active_pane(&mut self, axis: Axis) -> bool {
        self.split_tab_pane(self.active, axis)
    }

    /// Split the focused pane of the tab at `index` (the tab context menu
    /// splits any foreground tab without switching to it). Same refusals and
    /// side effects as [`Self::split_active_pane`].
    pub(crate) fn split_tab_pane(&mut self, index: usize, axis: Axis) -> bool {
        if self.confirm_close.is_some() {
            return false;
        }
        let Some(tab) = self.tabs.get(index) else {
            return false;
        };
        let Some(geo) = self.pane_geometry() else {
            return false;
        };
        let target = tab.tree.focus();
        let new_id = self.next_tab_id;
        let Some((tree, rect)) = plan_split(
            &tab.tree,
            target,
            axis,
            new_id,
            (geo.area, geo.divider, geo.min),
        ) else {
            log::debug!("split refused: pane {target} is too small or the tab is full");
            return false;
        };
        let (cols, rows) = geo.grid_for(rect);
        let cwd = self.split_cwd(tab);
        let Some(pane) = self.spawn_pane(new_id, cols, rows, cwd) else {
            return false;
        };
        self.next_tab_id = self.next_tab_id.wrapping_add(1);
        self.insert_split_pane_at(index, tree, pane);
        true
    }

    /// Split the focused pane of the foreground tab `tab_id` (tab context
    /// menu). The tab keeps its place and stays undisplayed if it was.
    pub(crate) fn split_tab_by_id(&mut self, tab_id: u64, axis: Axis) -> bool {
        match self.tab_index(tab_id) {
            Some(index) => self.split_tab_pane(index, axis),
            None => false,
        }
    }

    /// Whether the focused pane of the tab at `index` has room to split along
    /// `axis` (dry run of the same plan [`Self::split_tab_pane`] makes).
    pub(crate) fn can_split_tab(&self, index: usize, axis: Axis) -> bool {
        let (Some(tab), Some(geo)) = (self.tabs.get(index), self.pane_geometry()) else {
            return false;
        };
        plan_split(
            &tab.tree,
            tab.tree.focus(),
            axis,
            self.next_tab_id,
            (geo.area, geo.divider, geo.min),
        )
        .is_some()
    }

    /// A pane with a fresh terminal and shell at `cols` x `rows`, started in
    /// `cwd` (else `[shell] cwd`). Does not take the ID from the counter.
    pub(crate) fn spawn_pane(
        &self,
        id: u64,
        cols: usize,
        rows: usize,
        cwd: Option<String>,
    ) -> Option<Pane> {
        let terminal = crate::term::Terminal::new_with_config(cols, rows, self.theme, &self.config);
        let pty = match crate::pty::PtySession::spawn_with_size(
            cols,
            rows,
            self.waker(),
            &self.config,
            cwd.as_deref(),
        ) {
            Ok(pty) => pty,
            Err(e) => {
                log::error!("failed to spawn pty for pane: {e:#}");
                return None;
            }
        };
        let mut pane = Pane::new(id, terminal, pty);
        pane.spawn_cwd = cwd;
        Some(pane)
    }

    /// Adopt a planned split: the new pane (already focused by `tree`) joins
    /// the displayed tab and every pane is resized to its new rectangle.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn insert_split_pane(&mut self, tree: PaneTree, pane: Pane) {
        self.insert_split_pane_at(self.active, tree, pane);
    }

    /// [`Self::insert_split_pane`] for the tab at `index`; window chrome
    /// refreshes only when that tab is the displayed one.
    fn insert_split_pane_at(&mut self, index: usize, tree: PaneTree, pane: Pane) {
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        // The previously focused pane stops receiving keys.
        let old_focus = tab.tree.focus();
        if let Some(old) = tab.pane_mut(old_focus) {
            old.last_output = None;
            old.last_key_write = None;
        }
        log::debug!(
            "split pane {old_focus} of tab {}: new pane {} ({} panes)",
            tab.id,
            pane.id,
            tab.panes.len() + 1
        );
        tab.tree = tree;
        tab.panes.push(pane);
        self.after_layout_change(index == self.active);
    }

    /// Bookkeeping shared by every command that changes pane structure or
    /// geometry: drop stale pointer state, resize panes to the new layout,
    /// persist it, and repaint. `focus_changed` also refreshes window chrome.
    pub(crate) fn after_layout_change(&mut self, focus_changed: bool) {
        self.cancel_tab_drag();
        self.mouse_reported = None;
        self.last_mouse_report = None;
        self.session_changed();
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.invalidate();
        }
        self.sync_tab_sizes();
        if focus_changed {
            self.sync_window_title();
            self.sync_menu(false);
        }
        self.request_redraw();
    }

    /// Remove pane `pane_id` of tab `tab_id` (unguarded). A tab's last pane
    /// closes the tab instead. Returns `true` when no tabs remain and the
    /// caller should exit the event loop.
    pub(crate) fn close_pane(&mut self, tab_id: u64, pane_id: u64) -> bool {
        let Some(index) = self.tab_index(tab_id) else {
            return self.tabs.is_empty();
        };
        if self.tabs[index].remove_pane(pane_id) {
            log::debug!("closed pane {pane_id} of tab {tab_id}");
            self.reconcile_confirm_close();
            self.reconcile_tab_hover();
            self.after_layout_change(index == self.active);
            return false;
        }
        if self.tabs[index].panes.len() == 1 && self.tabs[index].pane(pane_id).is_some() {
            return self.close_tab(index);
        }
        false
    }

    /// Run a pane shortcut or menu command on the displayed tab.
    pub(crate) fn run_pane_command(&mut self, command: crate::input::PaneShortcut) {
        use crate::input::PaneShortcut;
        match command {
            PaneShortcut::SplitRight => {
                self.split_active_pane(Axis::Columns);
            }
            PaneShortcut::SplitDown => {
                self.split_active_pane(Axis::Rows);
            }
            PaneShortcut::Focus(dir) => {
                self.focus_pane_toward(dir);
            }
            PaneShortcut::Resize(dir) => {
                self.resize_pane_toward(dir);
            }
            PaneShortcut::ToggleZoom => {
                self.toggle_pane_zoom();
            }
            PaneShortcut::Equalize => {
                self.equalize_panes();
            }
        }
    }

    /// Move focus to the neighbouring pane in `dir` (leaves zoom).
    pub(crate) fn focus_pane_toward(&mut self, dir: Direction) -> bool {
        if self.confirm_close.is_some() {
            return false;
        }
        let Some(geo) = self.pane_geometry() else {
            return false;
        };
        let (area, divider, min) = (geo.area, geo.divider, geo.min);
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return false;
        };
        let moved = tab.tree.focus_neighbor(dir, area, divider, min);
        if let Some(id) = moved {
            tab.pane_focused(id);
            self.after_layout_change(true);
        }
        moved.is_some()
    }

    /// Move the nearest divider around the focused pane toward `dir` by
    /// `[panes] resize_step` cells.
    pub(crate) fn resize_pane_toward(&mut self, dir: Direction) -> bool {
        if self.confirm_close.is_some() {
            return false;
        }
        let Some(geo) = self.pane_geometry() else {
            return false;
        };
        let cells = self.config.panes.resize_step.max(1) as f32;
        let step = match dir {
            Direction::Left | Direction::Right => geo.cell_width * cells,
            Direction::Up | Direction::Down => geo.line_height * cells,
        }
        .round()
        .max(1.0) as u32;
        let (area, divider, min) = (geo.area, geo.divider, geo.min);
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return false;
        };
        if tab.tree.zoomed().is_some() {
            return false;
        }
        let focus = tab.tree.focus();
        let changed = tab.tree.resize(focus, dir, step, area, divider, min);
        if changed {
            self.after_layout_change(false);
        }
        changed
    }

    /// Toggle zoom of the focused pane (no effect on a single pane).
    pub(crate) fn toggle_pane_zoom(&mut self) -> bool {
        if self.confirm_close.is_some() {
            return false;
        }
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return false;
        };
        if tab.panes.len() < 2 {
            return false;
        }
        tab.tree.toggle_zoom();
        self.after_layout_change(false);
        true
    }

    /// Give panes equal space.
    pub(crate) fn equalize_panes(&mut self) -> bool {
        if self.confirm_close.is_some() {
            return false;
        }
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return false;
        };
        if tab.tree.zoomed().is_some() {
            tab.tree.clear_zoom();
        }
        let changed = tab.tree.equalize();
        self.after_layout_change(false);
        changed
    }
}

/// Everything needed to size panes, borrowed from the app's fields so the
/// caller can still mutate `tabs` while holding it.
pub(crate) struct PaneGeometry<'a> {
    /// Terminal area below the tab bar, in physical pixels.
    pub area: Rect,
    /// Divider thickness in physical pixels.
    pub divider: u32,
    pub min: MinSize,
    pub scale: f32,
    pub cell_width: f32,
    pub line_height: f32,
    pub terminal: &'a TerminalConfig,
}

impl<'a> PaneGeometry<'a> {
    pub(crate) fn new(
        window: (u32, u32),
        scale: f32,
        tab_count: usize,
        cell: (f32, f32),
        config: (&'a TabbarConfig, &'a TerminalConfig, &'a PanesConfig),
    ) -> Self {
        let (tabbar, terminal, panes) = config;
        Self {
            area: pane_area(window.0, window.1, scale, tab_count, tabbar),
            divider: divider_px(scale, panes),
            min: min_pane_size(cell.0, cell.1, scale, terminal),
            scale,
            cell_width: cell.0,
            line_height: cell.1,
            terminal,
        }
    }

    /// Grid size for a pane occupying `rect` (its left prompt gutter is
    /// carved out first, as for a whole-window grid before).
    pub(crate) fn grid_for(&self, rect: Rect) -> (usize, usize) {
        super::compute_grid_size(
            term_width_px(rect.w, self.scale, self.terminal),
            rect.h.max(1),
            self.cell_width,
            self.line_height,
            self.terminal,
        )
    }

    /// Layout of `tab`'s visible panes (only the zoomed pane while zoomed).
    pub(crate) fn layout(&self, tab: &Tab) -> Layout {
        tab.tree.layout(self.area, self.divider, self.min)
    }
}

/// Terminal area for a window of `width` x `height` physical pixels.
pub(crate) fn pane_area(
    width: u32,
    height: u32,
    scale: f32,
    tab_count: usize,
    tabbar: &TabbarConfig,
) -> Rect {
    let top = tab_bar_px(scale, tab_count, tabbar).max(0.0).round() as u32;
    Rect::new(
        0,
        top,
        width.max(1),
        term_height_px(height.max(1), scale, tab_count, tabbar),
    )
}

/// Divider thickness in physical pixels (`[panes] divider_width` points at
/// the current scale; always whole device pixels so edges stay shared).
pub(crate) fn divider_px(scale: f32, config: &PanesConfig) -> u32 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    (config.divider_width * scale).round().max(0.0) as u32
}

/// Smallest pane: `[terminal] min_dim` cells plus the prompt gutter.
pub(crate) fn min_pane_size(
    cell_width: f32,
    line_height: f32,
    scale: f32,
    terminal: &TerminalConfig,
) -> MinSize {
    let cells = terminal.min_dim.max(1) as f32;
    let ceil = |v: f32| {
        if v.is_finite() && v > 0.0 {
            v.ceil() as u32
        } else {
            1
        }
    };
    MinSize {
        w: ceil(cell_width * cells).saturating_add(prompt_gutter_px(scale, terminal) as u32),
        h: ceil(line_height * cells),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panes::{Axis, PaneTree};

    fn geometry<'a>(
        tabbar: &'a TabbarConfig,
        terminal: &'a TerminalConfig,
        panes: &'a PanesConfig,
    ) -> PaneGeometry<'a> {
        PaneGeometry::new((800, 638), 1.0, 2, (8.0, 16.0), (tabbar, terminal, panes))
    }

    #[test]
    fn single_pane_grid_matches_the_whole_window_grid() {
        let (tabbar, terminal, panes) = (
            TabbarConfig::default(),
            TerminalConfig::default(),
            PanesConfig::default(),
        );
        let geo = geometry(&tabbar, &terminal, &panes);
        let tree = PaneTree::new(1);
        let layout = tree.layout(geo.area, geo.divider, geo.min);
        let (_, rect) = layout.panes[0];
        assert_eq!(rect, geo.area);
        let whole = super::super::compute_grid_size(
            term_width_px(800, 1.0, &terminal),
            term_height_px(638, 1.0, 2, &tabbar),
            8.0,
            16.0,
            &terminal,
        );
        assert_eq!(geo.grid_for(rect), whole);
    }

    #[test]
    fn split_panes_get_smaller_clamped_grids() {
        let (tabbar, terminal, panes) = (
            TabbarConfig::default(),
            TerminalConfig::default(),
            PanesConfig::default(),
        );
        let geo = geometry(&tabbar, &terminal, &panes);
        let mut tree = PaneTree::new(1);
        tree.split(1, Axis::Columns, 2);
        let layout = tree.layout(geo.area, geo.divider, geo.min);
        let whole = geo.grid_for(geo.area);
        for (_, rect) in &layout.panes {
            let (cols, rows) = geo.grid_for(*rect);
            assert!(cols < whole.0 && cols >= 1);
            assert_eq!(rows, whole.1);
        }
        // The divider consumed whole device pixels between the panes.
        assert_eq!(layout.dividers[0].rect.w, divider_px(1.0, &panes));
    }

    #[test]
    fn divider_is_whole_device_pixels_at_any_scale() {
        let mut panes = PanesConfig {
            divider_width: 1.0,
            ..PanesConfig::default()
        };
        assert_eq!(divider_px(2.0, &panes), 2);
        assert_eq!(divider_px(1.5, &panes), 2);
        assert_eq!(divider_px(f32::NAN, &panes), 1);
        panes.divider_width = 0.0;
        assert_eq!(divider_px(2.0, &panes), 0);
    }

    #[test]
    fn minimum_pane_is_one_cell_plus_the_gutter() {
        let terminal = TerminalConfig::default();
        let min = min_pane_size(8.4, 17.5, 1.0, &terminal);
        assert_eq!(min.h, 18);
        assert!(min.w >= 9);
        assert_eq!(min_pane_size(0.0, f32::NAN, 1.0, &terminal).h, 1);
    }
}

#[cfg(test)]
mod command_tests {
    use super::*;
    use crate::app::{AppStartup, Tab};
    use crate::pty::PtyEvent;
    use crate::term::Terminal;
    use crate::theme::Theme;
    use std::time::Instant;

    type Output = Box<dyn Fn(PtyEvent)>;

    fn app() -> App {
        let mut config = crate::config::Config::default();
        config.update.enabled = false;
        config.window.confirm_close = "never".into();
        App::new(
            None,
            Theme::default(),
            config,
            AppStartup {
                config_path_override: None,
                cli_theme: None,
                config_corrupt: false,
            },
            std::sync::Arc::new(std::sync::Mutex::new(crate::logbuf::LogBuffer::new(16))),
        )
    }

    fn stub_pane(id: u64) -> (Pane, Output) {
        let (pty, output, _input) = crate::pty::test_support::session();
        let mut pane = Pane::new(id, Terminal::new(20, 2, Theme::default()), pty);
        pane.visual_dirty = false;
        (pane, Box::new(output))
    }

    /// One tab with a single stub pane, plus its output injector.
    fn app_with_tab() -> (App, Output) {
        let mut app = app();
        let (pty, output, _input) = crate::pty::test_support::session();
        let mut tab = Tab::new(0, Terminal::new(20, 2, Theme::default()), pty);
        tab.focused_mut().visual_dirty = false;
        app.tabs.push(tab);
        app.next_tab_id = 1;
        (app, Box::new(output))
    }

    /// Split the active tab the way `split_active_pane` does, minus the
    /// window-dependent geometry and the real PTY.
    fn split(app: &mut App, axis: Axis) -> (u64, Output) {
        let id = app.next_tab_id;
        app.next_tab_id += 1;
        let tab = &app.tabs[app.active];
        let (tree, _) = plan_split(
            &tab.tree,
            tab.tree.focus(),
            axis,
            id,
            (Rect::new(0, 0, 800, 600), 1, MinSize { w: 8, h: 16 }),
        )
        .expect("room to split");
        let (pane, output) = stub_pane(id);
        app.insert_split_pane(tree, pane);
        (id, output)
    }

    #[test]
    fn splitting_an_inactive_tab_leaves_the_displayed_tab_alone() {
        let (mut app, _first) = app_with_tab();
        let (pty, _output, _input) = crate::pty::test_support::session();
        app.tabs
            .push(Tab::new(1, Terminal::new(20, 2, Theme::default()), pty));
        app.next_tab_id = 2;
        app.active = 0;
        let (tree, _) = plan_split(
            &app.tabs[1].tree,
            app.tabs[1].tree.focus(),
            Axis::Rows,
            2,
            (Rect::new(0, 0, 800, 600), 1, MinSize { w: 8, h: 16 }),
        )
        .expect("room to split");
        let (pane, _out) = stub_pane(2);
        app.insert_split_pane_at(1, tree, pane);
        // The targeted tab gained the focused new pane; the displayed one is untouched.
        assert_eq!(app.tabs[1].panes.len(), 2);
        assert_eq!(app.tabs[1].tree.focus(), 2);
        assert_eq!(app.tabs[0].panes.len(), 1);
        assert_eq!(app.active, 0);
        // Without a window there is no geometry: every entry point refuses.
        assert!(!app.can_split_tab(1, Axis::Columns));
        assert!(!app.split_tab_by_id(1, Axis::Columns));
        assert!(!app.split_tab_by_id(99, Axis::Rows));
        assert_eq!(app.tabs[1].panes.len(), 2);
    }

    fn drain(app: &mut App) {
        for _ in 0..128 {
            app.pty_schedule.begin_turn();
            if app.drain_pty() || !app.pty_pending {
                return;
            }
        }
        panic!("stranded PTY continuation");
    }

    fn screen(pane: &Pane) -> String {
        pane.terminal.grid().view_rows()[0]
            .iter()
            .map(|cell| cell.ch)
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    #[test]
    fn a_divider_drag_centres_the_strip_on_the_pointer_and_resizes_live() {
        assert_eq!(drag_target(100.0, 4), 98.0);
        assert_eq!(drag_target(100.0, 0), 100.0);
        // Dragging through the tree moves the strip under the pointer.
        let area = Rect::new(0, 0, 1000, 600);
        let min = MinSize { w: 8, h: 16 };
        let mut tree = PaneTree::new(1);
        tree.split(1, Axis::Columns, 2);
        let divider = tree.layout(area, 4, min).dividers[0];
        assert!(tree.drag_divider(divider.id, drag_target(300.0, 4), area, 4, min));
        let moved = tree.layout(area, 4, min).dividers[0];
        assert_eq!(moved.rect.x + moved.rect.w / 2, 300);
    }

    #[test]
    fn an_app_without_a_window_has_no_pane_under_the_pointer_and_drags_nothing() {
        let (mut app, _first) = app_with_tab();
        let (_second, _out) = split(&mut app, Axis::Columns);
        assert!(app.pane_under(10.0, 10.0).is_none());
        assert!(app.divider_under(10.0, 10.0).is_none());
        app.cursor_pos = Some((10.0, 10.0));
        assert!(!app.begin_pane_drag());
        assert!(!app.end_pane_drag());
        // A stale drag (pane count changed, or no geometry) ends quietly.
        app.pane_drag = Some(PaneDrag {
            tab: 0,
            divider: 0,
            axis: Axis::Columns,
            panes: 2,
        });
        app.drag_pane_divider(50.0, 50.0);
        assert!(app.pane_drag.is_none());
    }

    #[test]
    fn plan_split_keeps_both_halves_usable() {
        let area = Rect::new(0, 0, 100, 100);
        let min = MinSize { w: 30, h: 30 };
        let tree = PaneTree::new(1);
        let (split, new_rect) = plan_split(&tree, 1, Axis::Columns, 2, (area, 1, min)).unwrap();
        assert_eq!(split.focus(), 2);
        assert!(new_rect.w >= min.w && new_rect.h == 100);
        // 100 px cannot hold three 30 px columns plus dividers.
        let (two, _) = plan_split(&tree, 1, Axis::Columns, 2, (area, 1, min)).unwrap();
        assert!(plan_split(&two, 2, Axis::Columns, 3, (area, 1, min)).is_none());
        // Unknown target and a duplicate ID are refused too.
        assert!(plan_split(&tree, 9, Axis::Rows, 2, (area, 1, min)).is_none());
        assert!(plan_split(&two, 1, Axis::Rows, 2, (area, 1, min)).is_none());
    }

    #[test]
    fn plan_split_leaves_zoom_and_never_exceeds_the_pane_cap() {
        let area = Rect::new(0, 0, 4000, 4000);
        let min = MinSize { w: 8, h: 8 };
        let mut tree = PaneTree::new(0);
        for id in 1..crate::panes::MAX_PANES_PER_TAB as u64 {
            assert!(tree.split(id - 1, Axis::Columns, id));
        }
        assert!(plan_split(&tree, 0, Axis::Rows, 99, (area, 1, min)).is_none());
        let mut small = PaneTree::new(1);
        small.split(1, Axis::Columns, 2);
        small.toggle_zoom();
        let (planned, _) = plan_split(&small, 2, Axis::Rows, 3, (area, 1, min)).unwrap();
        assert_eq!(planned.zoomed(), None);
    }

    #[test]
    fn a_split_adds_a_live_pane_and_focuses_it() {
        let (mut app, _first) = app_with_tab();
        let (second, _out) = split(&mut app, Axis::Columns);
        let tab = &app.tabs[0];
        assert_eq!(tab.panes.len(), 2);
        assert_eq!(tab.tree.focus(), second);
        assert_eq!(tab.tree.leaves(), vec![0, second]);
        // The tab keeps its identity; panes share the ID counter.
        assert_eq!(tab.id, 0);
        assert_eq!(app.next_tab_id, second + 1);
    }

    #[test]
    fn every_panes_output_is_parsed_not_only_the_focused_ones() {
        let (mut app, first) = app_with_tab();
        let (second, second_out) = split(&mut app, Axis::Rows);
        first(PtyEvent::Data(b"left".to_vec()));
        second_out(PtyEvent::Data(b"right".to_vec()));
        drain(&mut app);
        assert_eq!(screen(app.tabs[0].pane(0).unwrap()), "left");
        assert_eq!(screen(app.tabs[0].pane(second).unwrap()), "right");
        // Both panes redraw; neither starves behind the other.
        assert!(app.tabs[0].panes.iter().all(|pane| pane.visual_dirty));
    }

    #[test]
    fn a_flooding_pane_cannot_starve_its_sibling() {
        let (mut app, first) = app_with_tab();
        let (second, second_out) = split(&mut app, Axis::Columns);
        for _ in 0..64 {
            first(PtyEvent::Data(vec![b'x'; 4096]));
        }
        second_out(PtyEvent::Data(b"quiet".to_vec()));
        // The sibling is served within the first couple of budgeted turns,
        // while the flood still has output queued behind it.
        for _ in 0..3 {
            app.pty_schedule.begin_turn();
            app.drain_pty();
        }
        assert_eq!(screen(app.tabs[0].pane(second).unwrap()), "quiet");
        assert!(
            app.tabs[0].pane(0).unwrap().pty.output_pending(),
            "the flood was not drained ahead of its sibling"
        );
    }

    #[test]
    fn a_shell_exit_closes_only_its_pane_and_the_last_exit_closes_the_tab() {
        let (mut app, first) = app_with_tab();
        let (second, second_out) = split(&mut app, Axis::Columns);
        second_out(PtyEvent::Exit);
        drain(&mut app);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].tree.leaves(), vec![0]);
        assert_eq!(app.tabs[0].tree.focus(), 0, "focus falls to the sibling");
        assert!(app.tabs[0].pane(second).is_none());
        first(PtyEvent::Exit);
        drain(&mut app);
        assert!(app.tabs.is_empty());
    }

    #[test]
    fn close_pane_promotes_the_sibling_and_falls_back_to_closing_the_tab() {
        let (mut app, _first) = app_with_tab();
        let (second, _out) = split(&mut app, Axis::Columns);
        assert!(!app.close_pane(0, second));
        assert_eq!(app.tabs[0].panes.len(), 1);
        // The only pane left: the same command closes the tab.
        assert!(app.close_pane(0, 0));
        assert!(app.tabs.is_empty());
    }

    #[test]
    fn close_shortcut_closes_the_focused_pane_before_the_tab() {
        let (mut app, _first) = app_with_tab();
        let (_second, _out) = split(&mut app, Axis::Columns);
        assert!(!app.request_close_active_pane());
        assert_eq!(app.tabs[0].panes.len(), 1);
        assert!(app.request_close_active_pane(), "last tab: exit the loop");
    }

    #[test]
    fn closing_a_pane_with_a_running_job_asks_first() {
        let (mut app, _first) = app_with_tab();
        app.config.window.confirm_close = "running".into();
        let (second, _out) = split(&mut app, Axis::Columns);
        app.tabs[0].pane_mut(second).unwrap().running = true;
        assert!(!app.request_close_active_pane());
        let confirm = app.confirm_close.as_ref().expect("job in the pane");
        assert_eq!(
            confirm.action,
            crate::app::confirm::PendingClose::Pane {
                tab: 0,
                pane: second
            }
        );
        assert_eq!(confirm.jobs.len(), 1);
        assert_eq!(confirm.jobs[0].pane_id, second);
        assert_eq!(app.tabs[0].panes.len(), 2, "nothing closed yet");
        assert!(!app.confirm_pending_close());
        assert_eq!(app.tabs[0].panes.len(), 1);
        assert!(app.tabs[0].pane(second).is_none());
    }

    #[test]
    fn closing_an_excluded_pane_does_not_check_its_siblings() {
        let (mut app, _first) = app_with_tab();
        app.config.window.confirm_close = "running".into();
        let (second, _out) = split(&mut app, Axis::Columns);
        app.tabs[0].pane_mut(0).unwrap().running = true;
        let pane = app.tabs[0].pane_mut(second).unwrap();
        pane.running = true;
        pane.set_cached_command_for_test(Some("ssh".into()));

        assert!(!app.request_close_pane(0, second));
        assert!(app.confirm_close.is_none());
        assert!(app.tabs[0].pane(second).is_none());
        assert!(app.tabs[0].pane(0).is_some());
    }

    #[test]
    fn a_running_job_in_an_unfocused_pane_guards_closing_the_tab() {
        let (mut app, _first) = app_with_tab();
        app.config.window.confirm_close = "running".into();
        let (_second, _out) = split(&mut app, Axis::Columns);
        app.tabs[0].pane_mut(0).unwrap().running = true;
        assert!(!app.request_close_tab(0));
        let confirm = app
            .confirm_close
            .as_ref()
            .expect("hidden pane's job counts");
        assert_eq!(confirm.jobs.len(), 1);
        assert_eq!(confirm.jobs[0].pane_id, 0);
    }

    #[test]
    fn pane_confirmation_is_dropped_when_its_pane_goes_away() {
        let (mut app, _first) = app_with_tab();
        app.config.window.confirm_close = "always".into();
        let (second, second_out) = split(&mut app, Axis::Columns);
        app.request_close_pane(0, second);
        assert!(app.confirm_close.is_some());
        second_out(PtyEvent::Exit);
        drain(&mut app);
        assert!(app.confirm_close.is_none());
    }

    #[test]
    fn zoom_toggle_needs_a_split_and_equalize_unzooms() {
        let (mut app, _first) = app_with_tab();
        assert!(!app.toggle_pane_zoom(), "a single pane never zooms");
        let (_second, _out) = split(&mut app, Axis::Columns);
        assert!(app.toggle_pane_zoom());
        assert!(app.tabs[0].tree.zoomed().is_some());
        app.equalize_panes();
        assert!(app.tabs[0].tree.zoomed().is_none());
        assert!(app.toggle_pane_zoom());
        assert!(app.toggle_pane_zoom());
        assert!(app.tabs[0].tree.zoomed().is_none());
    }

    #[test]
    fn tab_deref_follows_focus_unless_a_pointer_target_is_set() {
        let (mut app, first) = app_with_tab();
        let (second, second_out) = split(&mut app, Axis::Columns);
        first(PtyEvent::Data(b"one".to_vec()));
        second_out(PtyEvent::Data(b"two".to_vec()));
        drain(&mut app);
        let tab = &mut app.tabs[0];
        // The new pane is focused: "the active terminal" is pane two.
        assert_eq!(screen(tab), "two");
        // A wheel handler aims input at the hovered pane, not the focus.
        tab.input_target = Some(0);
        assert_eq!(screen(tab), "one");
        assert_eq!(tab.tree.focus(), second, "focus is untouched");
        assert!(std::ptr::eq(tab.focused(), tab.pane(second).unwrap()));
        // A target whose pane vanished falls back to the focused pane.
        tab.input_target = Some(9999);
        assert_eq!(screen(tab), "two");
        tab.input_target = None;
        assert_eq!(screen(tab), "two");
    }

    #[test]
    fn removing_the_targeted_or_focused_pane_never_leaves_deref_dangling() {
        let (mut app, _first) = app_with_tab();
        let (second, _out) = split(&mut app, Axis::Columns);
        app.tabs[0].input_target = Some(second);
        assert!(app.tabs[0].remove_pane(second));
        // `Deref` still resolves (to the surviving pane) and has a terminal.
        assert_eq!(app.tabs[0].terminal.cols(), 20);
        app.tabs[0].input_target = None;
    }

    #[test]
    fn a_bell_in_an_unwatched_pane_outlines_it_without_glowing_a_seen_tab() {
        let (mut app, _first) = app_with_tab();
        let (second, _out) = split(&mut app, Axis::Columns);
        app.focused = true;
        let now = Instant::now();
        // The focused pane of a watched tab: read on the spot.
        app.tab_wants_attention_from(0, Some(second), now);
        assert!(!app.tabs[0].pane(second).unwrap().pane_attention);
        // The visible but unfocused pane: outlined, but the tab need not glow.
        assert!(app.tab_wants_attention_from(0, Some(0), now));
        assert!(app.tabs[0].pane(0).unwrap().pane_attention);
        assert!(app.tabs[0].attention.is_none());
        // Looking at the pane (focusing it) reads it.
        app.tabs[0].pane_focused(0);
        assert!(!app.tabs[0].pane(0).unwrap().pane_attention);
    }

    #[test]
    fn a_bell_in_an_unseen_tab_glows_the_tab_and_marks_the_pane() {
        let (mut app, _first) = app_with_tab();
        let (second, _out) = split(&mut app, Axis::Columns);
        let (pty, _o, _i) = crate::pty::test_support::session();
        app.tabs.push(Tab::new(
            app.next_tab_id,
            Terminal::new(20, 2, Theme::default()),
            pty,
        ));
        app.focused = true;
        app.active = 1; // tab 0 is not on screen
        let now = Instant::now();
        assert!(app.tab_wants_attention_from(0, Some(second), now));
        assert_eq!(app.tabs[0].attention, Some(now));
        assert!(app.tabs[0].pane(second).unwrap().pane_attention);
        // Switching to the tab clears the glow and the focused pane's marker.
        app.tab_seen(0);
        assert!(app.tabs[0].attention.is_none());
        assert!(!app.tabs[0].pane(second).unwrap().pane_attention);
    }

    #[test]
    fn tab_seen_leaves_other_visible_panes_outlined_until_focused() {
        let (mut app, _first) = app_with_tab();
        let (second, _out) = split(&mut app, Axis::Columns);
        app.tabs[0].pane_mut(0).unwrap().pane_attention = true;
        app.tabs[0].pane_mut(second).unwrap().pane_attention = true;
        app.tab_seen(0);
        assert!(app.tabs[0].pane(0).unwrap().pane_attention);
        assert!(!app.tabs[0].pane(second).unwrap().pane_attention);
    }

    #[test]
    fn tab_badges_and_running_state_aggregate_across_panes() {
        let (mut app, first) = app_with_tab();
        let (second, second_out) = split(&mut app, Axis::Columns);
        // `working` reports in two different panes.
        first(PtyEvent::Data(
            b"\x1b]7501;?\x1b\\\x1b]7501;state=working:id=a\x1b\\".to_vec(),
        ));
        second_out(PtyEvent::Data(
            b"\x1b]7501;?\x1b\\\x1b]7501;state=working:id=b\x1b\\".to_vec(),
        ));
        drain(&mut app);
        let tab = &app.tabs[0];
        assert_eq!(tab.status_summary().working, 2);
        assert!(!tab.any_running());
        app.tabs[0].pane_mut(0).unwrap().running = true;
        assert!(app.tabs[0].any_running());
        let _ = second;
    }

    #[test]
    fn an_open_modal_blocks_pane_commands() {
        let (mut app, _first) = app_with_tab();
        let (_second, _out) = split(&mut app, Axis::Columns);
        app.confirm_close = Some(crate::app::confirm::ConfirmClose {
            action: crate::app::confirm::PendingClose::Quit,
            jobs: Vec::new(),
            excluded: Vec::new(),
            tab_count: 1,
        });
        assert!(!app.toggle_pane_zoom());
        assert!(!app.equalize_panes());
        assert!(!app.split_active_pane(Axis::Rows));
        assert!(!app.focus_pane_toward(Direction::Left));
    }
}
