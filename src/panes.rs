//! Pure split-pane model: a binary split tree of pane IDs, its pixel layout,
//! directional navigation, divider resizing, equalizing, and zoom.
//!
//! Nothing here touches the window, renderer, or terminals. A tab owns one
//! [`PaneTree`] plus the pane payloads keyed by [`PaneId`]; the app asks the
//! tree for rectangles and feeds them to the resize and render paths. All
//! geometry is integer device pixels with shared edges: sibling rectangles
//! plus the divider between them always tile their parent exactly.

/// Stable pane identity, unique across the whole process (not per tab).
pub type PaneId = u64;

/// Hard cap on panes per tab, enforced on split and on session restore.
pub const MAX_PANES_PER_TAB: usize = 16;

/// How a split divides its area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Children sit side by side: `a` left, `b` right (a "split right").
    Columns,
    /// Children are stacked: `a` top, `b` bottom (a "split down").
    Rows,
}

/// Direction for focus navigation and divider resizing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    /// The split axis a divider must have to move in this direction.
    fn axis(self) -> Axis {
        match self {
            Direction::Left | Direction::Right => Axis::Columns,
            Direction::Up | Direction::Down => Axis::Rows,
        }
    }

    /// `+1` when the divider coordinate grows in this direction, else `-1`.
    fn sign(self) -> i64 {
        match self {
            Direction::Right | Direction::Down => 1,
            Direction::Left | Direction::Up => -1,
        }
    }
}

/// Axis-aligned rectangle in device pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub const fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> u32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> u32 {
        self.y + self.h
    }

    /// Whether pixel `(x, y)` lies inside (right/bottom edges exclusive).
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x.is_finite()
            && y.is_finite()
            && x >= self.x as f32
            && y >= self.y as f32
            && x < self.right() as f32
            && y < self.bottom() as f32
    }
}

/// A draggable divider between two siblings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Divider {
    /// Preorder index of the owning split node; stable while the tree shape
    /// is unchanged, so a drag may hold it between frames.
    pub id: usize,
    pub axis: Axis,
    /// The painted/hit-testable strip between the two children.
    pub rect: Rect,
    /// The whole area the owning split divides (both children + divider).
    pub parent: Rect,
}

/// Result of laying a tree out in a rectangle.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub panes: Vec<(PaneId, Rect)>,
    pub dividers: Vec<Divider>,
}

impl Layout {
    pub fn rect_of(&self, id: PaneId) -> Option<Rect> {
        self.panes.iter().find(|(p, _)| *p == id).map(|(_, r)| *r)
    }

    /// Pane whose rectangle contains the pixel.
    pub fn pane_at(&self, x: f32, y: f32) -> Option<PaneId> {
        self.panes
            .iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(id, _)| *id)
    }

    /// Divider whose strip contains the pixel, widened by `slop` pixels on
    /// each side so a thin divider stays easy to grab.
    pub fn divider_at(&self, x: f32, y: f32, slop: f32) -> Option<Divider> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        self.dividers.iter().copied().find(|d| {
            let r = d.rect;
            let (sx, sy) = match d.axis {
                Axis::Columns => (slop, 0.0),
                Axis::Rows => (0.0, slop),
            };
            x >= r.x as f32 - sx
                && x < r.right() as f32 + sx
                && y >= r.y as f32 - sy
                && y < r.bottom() as f32 + sy
        })
    }
}

/// Minimum pane size in pixels (usually one cell).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MinSize {
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Leaf(PaneId),
    Split {
        axis: Axis,
        /// Fraction of the divider-less extent given to `a` (0.0..1.0).
        ratio: f32,
        a: Box<Node>,
        b: Box<Node>,
    },
}

/// One node of a tree flattened in preorder (the persisted form): a split
/// is followed by its first child's nodes, then its second child's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Leaf,
    Split { axis: Axis, ratio: f32 },
}

/// Outcome of [`PaneTree::close`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    /// The pane was removed; the tree still has panes.
    Removed,
    /// The pane is the only one left; the tree is unchanged and the caller
    /// should close the whole tab instead.
    Last,
    /// No such pane.
    Missing,
}

/// Binary split tree with a focused pane and an optional zoomed pane.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneTree {
    root: Node,
    focus: PaneId,
    zoom: Option<PaneId>,
}

impl PaneTree {
    /// A tree with a single pane.
    pub fn new(id: PaneId) -> Self {
        Self {
            root: Node::Leaf(id),
            focus: id,
            zoom: None,
        }
    }

    pub fn focus(&self) -> PaneId {
        self.focus
    }

    pub fn zoomed(&self) -> Option<PaneId> {
        self.zoom
    }

    /// Pane IDs in layout order (left-to-right / top-to-bottom).
    pub fn leaves(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        collect_leaves(&self.root, &mut out);
        out
    }

    pub fn len(&self) -> usize {
        count_leaves(&self.root)
    }

    /// The tree flattened in preorder. Its leaves are exactly
    /// [`Self::leaves`], in the same order.
    pub fn shape(&self) -> Vec<Shape> {
        let mut out = Vec::new();
        flatten(&self.root, &mut out);
        out
    }

    /// Rebuild a tree from [`Self::shape`] output with `ids` naming its
    /// leaves in order. `None` unless the nodes form exactly one tree with
    /// exactly `ids.len()` leaves (at most [`MAX_PANES_PER_TAB`]), the IDs
    /// are distinct, and every ratio is finite. Ratios clamp to `0..=1`.
    /// Focus starts on the first leaf and nothing is zoomed.
    pub fn from_shape(shape: &[Shape], ids: &[PaneId]) -> Option<Self> {
        if ids.is_empty() || ids.len() > MAX_PANES_PER_TAB || shape.len() != 2 * ids.len() - 1 {
            return None;
        }
        let mut unique = ids.to_vec();
        unique.sort_unstable();
        unique.dedup();
        if unique.len() != ids.len() {
            return None;
        }
        let (mut at, mut next) = (0, 0);
        let root = build(shape, ids, &mut at, &mut next, 0)?;
        (at == shape.len() && next == ids.len()).then(|| Self {
            focus: ids[0],
            root,
            zoom: None,
        })
    }

    pub fn contains(&self, id: PaneId) -> bool {
        contains_leaf(&self.root, id)
    }

    /// Move focus to `id`. Returns whether the pane exists. Focusing a
    /// pane other than the zoomed one leaves the zoom (the caller decides
    /// whether that is wanted; see [`Self::focus_neighbor`]).
    pub fn set_focus(&mut self, id: PaneId) -> bool {
        if !self.contains(id) {
            return false;
        }
        self.focus = id;
        if self.zoom.is_some_and(|z| z != id) {
            self.zoom = None;
        }
        true
    }

    /// Split `target` into `target` + `new_id`, focus the new pane, and
    /// leave zoom. Fails (returns false) when the pane is unknown, the id is
    /// already used, or the tab is at [`MAX_PANES_PER_TAB`].
    pub fn split(&mut self, target: PaneId, axis: Axis, new_id: PaneId) -> bool {
        if self.len() >= MAX_PANES_PER_TAB || self.contains(new_id) || !self.contains(target) {
            return false;
        }
        split_leaf(&mut self.root, target, axis, new_id);
        self.focus = new_id;
        self.zoom = None;
        true
    }

    /// Remove `id`; its sibling subtree takes the space. Focus moves to the
    /// first pane of that sibling when the focused pane closed.
    pub fn close(&mut self, id: PaneId) -> Closed {
        if !self.contains(id) {
            return Closed::Missing;
        }
        if self.len() == 1 {
            return Closed::Last;
        }
        let replacement = remove_leaf(&mut self.root, id);
        if self.focus == id {
            self.focus = replacement.unwrap_or_else(|| self.leaves()[0]);
        }
        if self.zoom == Some(id) {
            self.zoom = None;
        }
        Closed::Removed
    }

    /// Toggle zoom on the focused pane. A single pane never zooms.
    /// Returns the new zoom state.
    pub fn toggle_zoom(&mut self) -> bool {
        if self.zoom.is_some() {
            self.zoom = None;
        } else if self.len() > 1 {
            self.zoom = Some(self.focus);
        }
        self.zoom.is_some()
    }

    pub fn clear_zoom(&mut self) -> bool {
        self.zoom.take().is_some()
    }

    /// Rectangles for every visible pane. While zoomed, only the zoomed
    /// pane is returned, filling `area`, and there are no dividers.
    pub fn layout(&self, area: Rect, divider: u32, min: MinSize) -> Layout {
        if let Some(zoom) = self.zoom {
            return Layout {
                panes: vec![(zoom, area)],
                dividers: Vec::new(),
            };
        }
        self.layout_all(area, divider, min)
    }

    /// Rectangles for every pane as if nothing were zoomed. Navigation and
    /// resizing use this so geometry stays meaningful while zoomed.
    pub fn layout_all(&self, area: Rect, divider: u32, min: MinSize) -> Layout {
        let mut out = Layout::default();
        let mut counter = 0;
        layout_node(&self.root, area, divider, min, &mut counter, &mut out);
        out
    }

    /// Nearest pane from `id` in `dir`, by rectangle adjacency: the closest
    /// edge wins, then the largest overlap along the shared axis, then the
    /// first in layout order.
    pub fn neighbor(
        &self,
        id: PaneId,
        dir: Direction,
        area: Rect,
        divider: u32,
        min: MinSize,
    ) -> Option<PaneId> {
        let layout = self.layout_all(area, divider, min);
        let from = layout.rect_of(id)?;
        let mut best: Option<(u32, u32, PaneId)> = None;
        for &(other, r) in &layout.panes {
            if other == id {
                continue;
            }
            let (gap, overlap) = match dir {
                Direction::Left if r.right() <= from.x => (
                    from.x - r.right(),
                    overlap_len(from.y, from.bottom(), r.y, r.bottom()),
                ),
                Direction::Right if r.x >= from.right() => (
                    r.x - from.right(),
                    overlap_len(from.y, from.bottom(), r.y, r.bottom()),
                ),
                Direction::Up if r.bottom() <= from.y => (
                    from.y - r.bottom(),
                    overlap_len(from.x, from.right(), r.x, r.right()),
                ),
                Direction::Down if r.y >= from.bottom() => (
                    r.y - from.bottom(),
                    overlap_len(from.x, from.right(), r.x, r.right()),
                ),
                _ => continue,
            };
            if overlap == 0 {
                continue;
            }
            let better = match best {
                None => true,
                Some((g, o, _)) => gap < g || (gap == g && overlap > o),
            };
            if better {
                best = Some((gap, overlap, other));
            }
        }
        best.map(|(_, _, id)| id)
    }

    /// Focus the neighbor in `dir`. Leaves zoom (focusing another pane
    /// unzooms). Returns the newly focused pane when focus moved.
    pub fn focus_neighbor(
        &mut self,
        dir: Direction,
        area: Rect,
        divider: u32,
        min: MinSize,
    ) -> Option<PaneId> {
        let target = self.neighbor(self.focus, dir, area, divider, min)?;
        self.set_focus(target);
        Some(target)
    }

    /// Move the nearest divider of the matching axis around `id` by
    /// `delta_px` in `dir`, clamped so both sides keep `min`. Returns
    /// whether any ratio changed.
    pub fn resize(
        &mut self,
        id: PaneId,
        dir: Direction,
        delta_px: u32,
        area: Rect,
        divider: u32,
        min: MinSize,
    ) -> bool {
        if delta_px == 0 {
            return false;
        }
        let signed = dir.sign() * i64::from(delta_px);
        matches!(
            resize_node(&mut self.root, area, id, dir.axis(), signed, divider, min),
            Resize::Done
        )
    }

    /// Place divider `divider_id` so the first child ends at `pos` (an
    /// absolute pixel coordinate along the divider's axis), clamped to the
    /// minimum sizes. Returns whether a ratio changed.
    pub fn drag_divider(
        &mut self,
        divider_id: usize,
        pos: f32,
        area: Rect,
        divider: u32,
        min: MinSize,
    ) -> bool {
        if !pos.is_finite() {
            return false;
        }
        let mut counter = 0;
        drag_node(
            &mut self.root,
            area,
            divider_id,
            pos,
            divider,
            min,
            &mut counter,
        )
    }

    /// Give panes along each split chain equal space (ratios follow leaf
    /// counts). Returns whether any ratio changed.
    pub fn equalize(&mut self) -> bool {
        equalize_node(&mut self.root)
    }
}

fn flatten(node: &Node, out: &mut Vec<Shape>) {
    match node {
        Node::Leaf(_) => out.push(Shape::Leaf),
        Node::Split { axis, ratio, a, b } => {
            out.push(Shape::Split {
                axis: *axis,
                ratio: *ratio,
            });
            flatten(a, out);
            flatten(b, out);
        }
    }
}

/// Consume one subtree from `shape[*at..]`, naming leaves from `ids[*next..]`.
fn build(
    shape: &[Shape],
    ids: &[PaneId],
    at: &mut usize,
    next: &mut usize,
    depth: usize,
) -> Option<Node> {
    // A tree of N <= 16 leaves is at most 15 splits deep; anything deeper is
    // a corrupt file, and bounding it bounds the recursion.
    if depth > MAX_PANES_PER_TAB {
        return None;
    }
    let node = *shape.get(*at)?;
    *at += 1;
    match node {
        Shape::Leaf => {
            let id = *ids.get(*next)?;
            *next += 1;
            Some(Node::Leaf(id))
        }
        Shape::Split { axis, ratio } => {
            if !ratio.is_finite() {
                return None;
            }
            let a = build(shape, ids, at, next, depth + 1)?;
            let b = build(shape, ids, at, next, depth + 1)?;
            Some(Node::Split {
                axis,
                ratio: ratio.clamp(0.0, 1.0),
                a: Box::new(a),
                b: Box::new(b),
            })
        }
    }
}

fn overlap_len(a0: u32, a1: u32, b0: u32, b1: u32) -> u32 {
    a1.min(b1).saturating_sub(a0.max(b0))
}

fn collect_leaves(node: &Node, out: &mut Vec<PaneId>) {
    match node {
        Node::Leaf(id) => out.push(*id),
        Node::Split { a, b, .. } => {
            collect_leaves(a, out);
            collect_leaves(b, out);
        }
    }
}

fn count_leaves(node: &Node) -> usize {
    match node {
        Node::Leaf(_) => 1,
        Node::Split { a, b, .. } => count_leaves(a) + count_leaves(b),
    }
}

fn contains_leaf(node: &Node, id: PaneId) -> bool {
    match node {
        Node::Leaf(leaf) => *leaf == id,
        Node::Split { a, b, .. } => contains_leaf(a, id) || contains_leaf(b, id),
    }
}

fn first_leaf(node: &Node) -> PaneId {
    match node {
        Node::Leaf(id) => *id,
        Node::Split { a, .. } => first_leaf(a),
    }
}

fn split_leaf(node: &mut Node, target: PaneId, axis: Axis, new_id: PaneId) -> bool {
    match node {
        Node::Leaf(id) if *id == target => {
            *node = Node::Split {
                axis,
                ratio: 0.5,
                a: Box::new(Node::Leaf(target)),
                b: Box::new(Node::Leaf(new_id)),
            };
            true
        }
        Node::Leaf(_) => false,
        Node::Split { a, b, .. } => {
            split_leaf(a, target, axis, new_id) || split_leaf(b, target, axis, new_id)
        }
    }
}

/// Remove leaf `id` (the tree has at least two leaves). Returns the first
/// leaf of the subtree that took its place.
fn remove_leaf(node: &mut Node, id: PaneId) -> Option<PaneId> {
    let Node::Split { a, b, .. } = node else {
        return None;
    };
    if matches!(**a, Node::Leaf(leaf) if leaf == id) {
        let sibling = std::mem::replace(&mut **b, Node::Leaf(0));
        let first = first_leaf(&sibling);
        *node = sibling;
        return Some(first);
    }
    if matches!(**b, Node::Leaf(leaf) if leaf == id) {
        let sibling = std::mem::replace(&mut **a, Node::Leaf(0));
        let first = first_leaf(&sibling);
        *node = sibling;
        return Some(first);
    }
    remove_leaf(a, id).or_else(|| remove_leaf(b, id))
}

/// Split `total` pixels (including one divider) into `(a, b)` extents,
/// giving `a` its `ratio` share and keeping both at least `min` when the
/// space allows; otherwise the extent is split evenly.
fn split_extent(total: u32, divider: u32, ratio: f32, min: u32) -> (u32, u32) {
    let divider = divider.min(total.saturating_sub(2));
    let avail = total.saturating_sub(divider);
    if avail < 2 {
        return (avail, 0);
    }
    let min = min.max(1);
    let ratio = if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let want = (avail as f32 * ratio).round() as u32;
    let a = if avail >= min.saturating_mul(2) {
        want.clamp(min, avail - min)
    } else {
        avail / 2
    };
    (a, avail - a)
}

/// Inclusive bounds for the first child's extent within `avail` (>= 2)
/// divider-less pixels. Always `lo <= hi`: when the space cannot hold two
/// minimum-size panes the only allowed position is the even split, as in
/// [`split_extent`].
fn extent_bounds(avail: u32, min: u32) -> (u32, u32) {
    let min = min.max(1);
    if avail >= min.saturating_mul(2) {
        (min, avail - min)
    } else {
        (avail / 2, avail / 2)
    }
}

fn child_areas(
    axis: Axis,
    ratio: f32,
    area: Rect,
    divider: u32,
    min: MinSize,
) -> (Rect, Rect, Rect) {
    match axis {
        Axis::Columns => {
            let d = divider.min(area.w.saturating_sub(2));
            let (aw, bw) = split_extent(area.w, d, ratio, min.w);
            (
                Rect::new(area.x, area.y, aw, area.h),
                Rect::new(area.x + aw, area.y, d, area.h),
                Rect::new(area.x + aw + d, area.y, bw, area.h),
            )
        }
        Axis::Rows => {
            let d = divider.min(area.h.saturating_sub(2));
            let (ah, bh) = split_extent(area.h, d, ratio, min.h);
            (
                Rect::new(area.x, area.y, area.w, ah),
                Rect::new(area.x, area.y + ah, area.w, d),
                Rect::new(area.x, area.y + ah + d, area.w, bh),
            )
        }
    }
}

fn layout_node(
    node: &Node,
    area: Rect,
    divider: u32,
    min: MinSize,
    counter: &mut usize,
    out: &mut Layout,
) {
    match node {
        Node::Leaf(id) => out.panes.push((*id, area)),
        Node::Split { axis, ratio, a, b } => {
            let id = *counter;
            *counter += 1;
            let (ra, rd, rb) = child_areas(*axis, *ratio, area, divider, min);
            out.dividers.push(Divider {
                id,
                axis: *axis,
                rect: rd,
                parent: area,
            });
            layout_node(a, ra, divider, min, counter, out);
            layout_node(b, rb, divider, min, counter, out);
        }
    }
}

enum Resize {
    NotFound,
    /// Found the pane but no matching divider is at this level yet.
    Pending,
    /// A divider moved (or was already at its limit): stop searching.
    Done,
}

fn resize_node(
    node: &mut Node,
    area: Rect,
    id: PaneId,
    axis: Axis,
    signed_px: i64,
    divider: u32,
    min: MinSize,
) -> Resize {
    match node {
        Node::Leaf(leaf) => {
            if *leaf == id {
                Resize::Pending
            } else {
                Resize::NotFound
            }
        }
        Node::Split {
            axis: node_axis,
            ratio,
            a,
            b,
        } => {
            let (ra, _, rb) = child_areas(*node_axis, *ratio, area, divider, min);
            let in_a = contains_leaf(a, id);
            let child = if in_a { (&mut **a, ra) } else { (&mut **b, rb) };
            match resize_node(child.0, child.1, id, axis, signed_px, divider, min) {
                Resize::NotFound => Resize::NotFound,
                Resize::Done => Resize::Done,
                Resize::Pending => {
                    if *node_axis != axis {
                        return Resize::Pending;
                    }
                    let (total, min_px) = match axis {
                        Axis::Columns => (area.w, min.w),
                        Axis::Rows => (area.h, min.h),
                    };
                    let d = divider.min(total.saturating_sub(2));
                    let (cur_a, _) = split_extent(total, d, *ratio, min_px);
                    let avail = total.saturating_sub(d);
                    if avail < 2 {
                        return Resize::Done;
                    }
                    let (lo, hi) = extent_bounds(avail, min_px);
                    let next = (i64::from(cur_a) + signed_px).clamp(i64::from(lo), i64::from(hi));
                    *ratio = next as f32 / avail as f32;
                    Resize::Done
                }
            }
        }
    }
}

fn drag_node(
    node: &mut Node,
    area: Rect,
    target: usize,
    pos: f32,
    divider: u32,
    min: MinSize,
    counter: &mut usize,
) -> bool {
    let Node::Split { axis, ratio, a, b } = node else {
        return false;
    };
    let id = *counter;
    *counter += 1;
    let (ra, _, rb) = child_areas(*axis, *ratio, area, divider, min);
    if id == target {
        let (origin, total, min_px) = match axis {
            Axis::Columns => (area.x, area.w, min.w),
            Axis::Rows => (area.y, area.h, min.h),
        };
        let d = divider.min(total.saturating_sub(2));
        let avail = total.saturating_sub(d);
        if avail < 2 {
            return false;
        }
        let (lo, hi) = extent_bounds(avail, min_px);
        let (lo, hi) = (lo as f32, hi as f32);
        let wanted = (pos - origin as f32).clamp(lo, hi);
        let next = wanted.round() / avail as f32;
        let changed = (next - *ratio).abs() > f32::EPSILON;
        *ratio = next;
        return changed;
    }
    drag_node(a, ra, target, pos, divider, min, counter)
        || drag_node(b, rb, target, pos, divider, min, counter)
}

fn equalize_node(node: &mut Node) -> bool {
    let Node::Split { ratio, a, b, axis } = node else {
        return false;
    };
    let axis = *axis;
    let mut changed = equalize_node(a);
    changed |= equalize_node(b);
    let la = same_axis_leaves(a, axis);
    let lb = same_axis_leaves(b, axis);
    let next = la as f32 / (la + lb) as f32;
    if (next - *ratio).abs() > f32::EPSILON {
        *ratio = next;
        changed = true;
    }
    changed
}

/// Leaves a child contributes along `axis`: a same-axis subtree counts all
/// its leaves in that chain, a cross-axis subtree counts as one slot.
fn same_axis_leaves(node: &Node, axis: Axis) -> usize {
    match node {
        Node::Leaf(_) => 1,
        Node::Split {
            axis: node_axis,
            a,
            b,
            ..
        } => {
            if *node_axis == axis {
                same_axis_leaves(a, axis) + same_axis_leaves(b, axis)
            } else {
                1
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::new(0, 40, 1000, 600);
    const MIN: MinSize = MinSize { w: 10, h: 20 };

    fn area_sum(layout: &Layout) -> u64 {
        let panes: u64 = layout
            .panes
            .iter()
            .map(|(_, r)| u64::from(r.w) * u64::from(r.h))
            .sum();
        let dividers: u64 = layout
            .dividers
            .iter()
            .map(|d| u64::from(d.rect.w) * u64::from(d.rect.h))
            .sum();
        panes + dividers
    }

    fn assert_tiles(layout: &Layout, area: Rect) {
        // Exact tiling: pane + divider areas sum to the parent, and no two
        // rectangles overlap.
        assert_eq!(area_sum(layout), u64::from(area.w) * u64::from(area.h));
        let mut rects: Vec<Rect> = layout.panes.iter().map(|(_, r)| *r).collect();
        rects.extend(layout.dividers.iter().map(|d| d.rect));
        for (i, a) in rects.iter().enumerate() {
            assert!(a.x >= area.x && a.right() <= area.right());
            assert!(a.y >= area.y && a.bottom() <= area.bottom());
            for b in &rects[i + 1..] {
                let disjoint = a.right() <= b.x
                    || b.right() <= a.x
                    || a.bottom() <= b.y
                    || b.bottom() <= a.y
                    || a.w == 0
                    || a.h == 0
                    || b.w == 0
                    || b.h == 0;
                assert!(disjoint, "{a:?} overlaps {b:?}");
            }
        }
    }

    /// 1 | (2 / 3): a column split whose right side is stacked.
    fn l_shape() -> PaneTree {
        let mut t = PaneTree::new(1);
        assert!(t.split(1, Axis::Columns, 2));
        assert!(t.split(2, Axis::Rows, 3));
        t
    }

    #[test]
    fn resize_and_drag_survive_a_parent_below_two_minimums() {
        let tiny = Rect::new(0, 0, 15, 600);
        let mut t = PaneTree::new(1);
        assert!(t.split(1, Axis::Columns, 2));
        t.resize(1, Direction::Right, 5, tiny, 1, MIN);
        t.drag_divider(0, 12.0, tiny, 1, MIN);
        assert_tiles(&t.layout(tiny, 1, MIN), tiny);
    }

    #[test]
    fn single_pane_fills_the_area_without_dividers() {
        let t = PaneTree::new(7);
        let l = t.layout(AREA, 1, MIN);
        assert_eq!(l.panes, vec![(7, AREA)]);
        assert!(l.dividers.is_empty());
        assert_eq!(t.focus(), 7);
    }

    #[test]
    fn splits_tile_the_parent_exactly() {
        let t = l_shape();
        for divider in [0, 1, 2, 5] {
            let l = t.layout(AREA, divider, MIN);
            assert_eq!(l.panes.len(), 3);
            assert_eq!(l.dividers.len(), 2);
            assert_tiles(&l, AREA);
        }
    }

    #[test]
    fn split_focuses_the_new_pane_and_rejects_bad_requests() {
        let mut t = PaneTree::new(1);
        assert!(t.split(1, Axis::Columns, 2));
        assert_eq!(t.focus(), 2);
        assert!(!t.split(99, Axis::Rows, 3), "unknown target");
        assert!(!t.split(1, Axis::Rows, 2), "duplicate id");
        assert_eq!(t.leaves(), vec![1, 2]);
    }

    #[test]
    fn pane_count_is_capped() {
        let mut t = PaneTree::new(0);
        for id in 1..MAX_PANES_PER_TAB as u64 {
            assert!(t.split(id - 1, Axis::Columns, id));
        }
        assert_eq!(t.len(), MAX_PANES_PER_TAB);
        assert!(!t.split(0, Axis::Rows, 1000));
    }

    #[test]
    fn close_promotes_the_sibling_and_moves_focus() {
        let mut t = l_shape();
        t.set_focus(3);
        assert_eq!(t.close(3), Closed::Removed);
        assert_eq!(t.leaves(), vec![1, 2]);
        assert_eq!(t.focus(), 2);
        assert_eq!(t.close(1), Closed::Removed);
        assert_eq!(t.leaves(), vec![2]);
        assert_eq!(t.close(2), Closed::Last);
        assert_eq!(t.close(9), Closed::Missing);
        let l = t.layout(AREA, 1, MIN);
        assert_eq!(l.panes, vec![(2, AREA)]);
    }

    #[test]
    fn closing_a_non_focused_pane_keeps_focus() {
        let mut t = l_shape();
        t.set_focus(1);
        assert_eq!(t.close(3), Closed::Removed);
        assert_eq!(t.focus(), 1);
    }

    #[test]
    fn neighbor_follows_adjacency_in_nested_layouts() {
        let t = l_shape();
        let n = |id, dir| t.neighbor(id, dir, AREA, 1, MIN);
        assert_eq!(n(1, Direction::Right), Some(2), "first overlapping pane");
        assert_eq!(n(2, Direction::Left), Some(1));
        assert_eq!(n(3, Direction::Left), Some(1));
        assert_eq!(n(2, Direction::Down), Some(3));
        assert_eq!(n(3, Direction::Up), Some(2));
        assert_eq!(n(1, Direction::Left), None);
        assert_eq!(n(1, Direction::Up), None);
        assert_eq!(n(3, Direction::Down), None);
        assert_eq!(n(3, Direction::Right), None);
    }

    #[test]
    fn neighbor_prefers_the_larger_overlap() {
        // 1 on the left; right side stacked 2/3 with 3 much taller.
        let mut t = l_shape();
        let right = t.layout_all(AREA, 1, MIN);
        let top = right.rect_of(2).unwrap();
        // Drag the horizontal divider up so pane 3 dominates.
        let hdiv = right
            .dividers
            .iter()
            .find(|d| d.axis == Axis::Rows)
            .unwrap();
        assert!(t.drag_divider(hdiv.id, top.y as f32 + 100.0, AREA, 1, MIN));
        // Pane 1 spans the full height; its right neighbor is the one with
        // the largest overlap, which is now 3.
        assert_eq!(t.neighbor(1, Direction::Right, AREA, 1, MIN), Some(3));
    }

    #[test]
    fn focus_neighbor_unzooms() {
        let mut t = l_shape();
        t.set_focus(1);
        assert!(t.toggle_zoom());
        assert_eq!(
            t.focus_neighbor(Direction::Right, AREA, 1, MIN),
            Some(2),
            "navigation uses the unzoomed geometry"
        );
        assert_eq!(t.zoomed(), None);
        assert_eq!(t.focus(), 2);
    }

    #[test]
    fn zoom_shows_only_the_focused_pane_and_toggles_back() {
        let mut t = l_shape();
        t.set_focus(2);
        assert!(t.toggle_zoom());
        let l = t.layout(AREA, 1, MIN);
        assert_eq!(l.panes, vec![(2, AREA)]);
        assert!(l.dividers.is_empty());
        let all = t.layout_all(AREA, 1, MIN);
        assert_eq!(all.panes.len(), 3, "geometry of hidden panes stays");
        assert!(!t.toggle_zoom());
        assert_eq!(t.layout(AREA, 1, MIN).panes.len(), 3);
    }

    #[test]
    fn zoom_needs_a_split_and_dies_with_its_pane_or_a_split() {
        let mut single = PaneTree::new(1);
        assert!(!single.toggle_zoom());
        let mut t = l_shape();
        t.set_focus(3);
        t.toggle_zoom();
        assert_eq!(t.close(3), Closed::Removed);
        assert_eq!(t.zoomed(), None);
        t.set_focus(1);
        t.toggle_zoom();
        assert!(t.split(1, Axis::Rows, 9));
        assert_eq!(t.zoomed(), None, "splitting leaves zoom");
        assert_eq!(t.focus(), 9);
    }

    #[test]
    fn resize_moves_the_nearest_matching_divider() {
        let mut t = l_shape();
        let before = t.layout(AREA, 1, MIN);
        let w1 = before.rect_of(1).unwrap().w;
        // Pane 1 grows to the right.
        assert!(t.resize(1, Direction::Right, 50, AREA, 1, MIN));
        let after = t.layout(AREA, 1, MIN);
        assert_eq!(after.rect_of(1).unwrap().w, w1 + 50);
        assert_tiles(&after, AREA);
        // Pane 3 resizes vertically through the nested rows split, not the
        // outer columns divider.
        let h3 = after.rect_of(3).unwrap().h;
        assert!(t.resize(3, Direction::Up, 40, AREA, 1, MIN));
        let moved = t.layout(AREA, 1, MIN);
        assert_eq!(moved.rect_of(3).unwrap().h, h3 + 40);
        assert_eq!(moved.rect_of(1).unwrap().w, w1 + 50);
        assert_tiles(&moved, AREA);
    }

    #[test]
    fn resize_without_a_matching_divider_is_a_no_op() {
        let mut t = PaneTree::new(1);
        assert!(!t.resize(1, Direction::Right, 10, AREA, 1, MIN));
        let mut t = l_shape();
        // Pane 1 has no row split above or below it.
        assert!(!t.resize(1, Direction::Down, 10, AREA, 1, MIN));
        assert!(!t.resize(1, Direction::Right, 0, AREA, 1, MIN));
    }

    #[test]
    fn resize_clamps_to_the_minimum_pane_size() {
        let mut t = PaneTree::new(1);
        t.split(1, Axis::Columns, 2);
        t.resize(1, Direction::Right, 100_000, AREA, 1, MIN);
        let l = t.layout(AREA, 1, MIN);
        assert_eq!(l.rect_of(2).unwrap().w, MIN.w);
        assert_tiles(&l, AREA);
        t.resize(1, Direction::Left, 100_000, AREA, 1, MIN);
        let l = t.layout(AREA, 1, MIN);
        assert_eq!(l.rect_of(1).unwrap().w, MIN.w);
        assert_tiles(&l, AREA);
    }

    #[test]
    fn drag_places_the_divider_and_clamps() {
        let mut t = PaneTree::new(1);
        t.split(1, Axis::Rows, 2);
        let id = t.layout(AREA, 2, MIN).dividers[0].id;
        assert!(t.drag_divider(id, AREA.y as f32 + 200.0, AREA, 2, MIN));
        let l = t.layout(AREA, 2, MIN);
        assert_eq!(l.rect_of(1).unwrap().h, 200);
        assert_tiles(&l, AREA);
        assert!(t.drag_divider(id, -50.0, AREA, 2, MIN));
        assert_eq!(t.layout(AREA, 2, MIN).rect_of(1).unwrap().h, MIN.h);
        assert!(!t.drag_divider(id, f32::NAN, AREA, 2, MIN));
        assert!(!t.drag_divider(99, 100.0, AREA, 2, MIN));
    }

    #[test]
    fn equalize_gives_same_axis_chains_equal_shares() {
        let mut t = PaneTree::new(1);
        t.split(1, Axis::Columns, 2);
        t.split(2, Axis::Columns, 3);
        t.resize(1, Direction::Right, 300, AREA, 0, MIN);
        assert!(t.equalize());
        let l = t.layout(AREA, 0, MIN);
        let widths: Vec<u32> = l.panes.iter().map(|(_, r)| r.w).collect();
        let lo = *widths.iter().min().unwrap();
        let hi = *widths.iter().max().unwrap();
        assert!(hi - lo <= 1, "{widths:?}");
        assert!(!t.equalize(), "already equal");
    }

    #[test]
    fn tiny_areas_degrade_without_panicking_or_overflowing() {
        let t = l_shape();
        for (w, h) in [(0, 0), (1, 1), (2, 3), (3, 3), (5, 2)] {
            let area = Rect::new(4, 4, w, h);
            let l = t.layout(area, 3, MIN);
            assert_eq!(l.panes.len(), 3);
            for (_, r) in &l.panes {
                assert!(r.right() <= area.right() && r.bottom() <= area.bottom());
            }
        }
    }

    #[test]
    fn hit_testing_finds_panes_and_widened_dividers() {
        let t = l_shape();
        let l = t.layout(AREA, 4, MIN);
        let r1 = l.rect_of(1).unwrap();
        assert_eq!(l.pane_at(r1.x as f32 + 1.0, r1.y as f32 + 1.0), Some(1));
        assert_eq!(l.pane_at(-1.0, 0.0), None);
        assert_eq!(l.pane_at(f32::NAN, 0.0), None);
        let d = l.dividers[0];
        assert_eq!(d.axis, Axis::Columns);
        let mid_y = (d.rect.y + d.rect.h / 2) as f32;
        assert_eq!(l.divider_at(d.rect.x as f32 + 1.0, mid_y, 0.0), Some(d));
        assert_eq!(l.divider_at(d.rect.x as f32 - 2.0, mid_y, 0.0), None);
        assert_eq!(l.divider_at(d.rect.x as f32 - 2.0, mid_y, 3.0), Some(d));
    }

    #[test]
    fn set_focus_validates_and_leaves_a_foreign_zoom() {
        let mut t = l_shape();
        assert!(!t.set_focus(42));
        t.set_focus(1);
        t.toggle_zoom();
        assert!(t.set_focus(1));
        assert_eq!(t.zoomed(), Some(1));
        assert!(t.set_focus(2));
        assert_eq!(t.zoomed(), None);
    }

    #[test]
    fn shape_round_trips_a_nested_tree() {
        let mut t = l_shape();
        t.resize(1, Direction::Right, 50, AREA, 1, MIN);
        let shape = t.shape();
        assert_eq!(shape.len(), 5);
        assert!(matches!(
            shape[0],
            Shape::Split {
                axis: Axis::Columns,
                ..
            }
        ));
        assert!(matches!(shape[1], Shape::Leaf));
        assert!(matches!(
            shape[2],
            Shape::Split {
                axis: Axis::Rows,
                ..
            }
        ));
        let rebuilt = PaneTree::from_shape(&shape, &t.leaves()).unwrap();
        assert_eq!(rebuilt.leaves(), t.leaves());
        assert_eq!(rebuilt.layout(AREA, 1, MIN), {
            let mut expect = t.clone();
            expect.set_focus(1);
            expect.layout(AREA, 1, MIN)
        });
        assert_eq!(rebuilt.focus(), 1, "focus starts on the first leaf");
    }

    #[test]
    fn from_shape_rejects_corrupt_input() {
        let leaf = Shape::Leaf;
        let split = Shape::Split {
            axis: Axis::Columns,
            ratio: 0.5,
        };
        // Wrong node count, missing or extra leaves, duplicate IDs.
        assert!(PaneTree::from_shape(&[], &[]).is_none());
        assert!(PaneTree::from_shape(&[split, leaf], &[1, 2]).is_none());
        assert!(PaneTree::from_shape(&[leaf, leaf, leaf], &[1, 2, 3]).is_none());
        assert!(PaneTree::from_shape(&[split, leaf, leaf], &[1, 1]).is_none());
        assert!(PaneTree::from_shape(&[split, leaf, leaf], &[1]).is_none());
        assert!(PaneTree::from_shape(&[leaf], &[1, 2]).is_none());
        // Non-finite ratios are corrupt; finite ones clamp.
        let nan = Shape::Split {
            axis: Axis::Rows,
            ratio: f32::NAN,
        };
        assert!(PaneTree::from_shape(&[nan, leaf, leaf], &[1, 2]).is_none());
        let wild = Shape::Split {
            axis: Axis::Rows,
            ratio: 9.0,
        };
        let t = PaneTree::from_shape(&[wild, leaf, leaf], &[1, 2]).unwrap();
        assert_tiles(&t.layout(AREA, 1, MIN), AREA);
        // Too many panes for one tab.
        let n = MAX_PANES_PER_TAB + 1;
        let mut chain = Vec::new();
        for _ in 0..n - 1 {
            chain.push(split);
            chain.push(leaf);
        }
        chain.push(leaf);
        let ids: Vec<u64> = (0..n as u64).collect();
        assert!(PaneTree::from_shape(&chain, &ids).is_none());
    }

    #[test]
    fn from_shape_bounds_recursion_on_a_pathological_chain() {
        // 15 splits is legal (16 leaves); the same chain with 16 is not.
        let split = Shape::Split {
            axis: Axis::Columns,
            ratio: 0.5,
        };
        let build_chain = |splits: usize| {
            let mut shape = vec![split; splits];
            shape.extend(std::iter::repeat_n(Shape::Leaf, splits + 1));
            shape
        };
        let ids: Vec<u64> = (0..16).collect();
        assert!(PaneTree::from_shape(&build_chain(15), &ids).is_some());
        let too_deep = build_chain(40);
        let many: Vec<u64> = (0..41).collect();
        assert!(PaneTree::from_shape(&too_deep, &many).is_none());
    }
}
