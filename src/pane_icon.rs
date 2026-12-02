//! Tiny pane-layout glyphs shared by the native macOS menu bar and the egui tab
//! context menu.
//!
//! One canonical definition ([`PaneIcon::rects`]) feeds both consumers: egui
//! paints the rectangles directly, and the native menu rasterizes them into an
//! alpha-only RGBA bitmap (marked as a template image so AppKit tints it for
//! light and dark menus). Pure and headless-testable.

/// Side of the square design grid the rectangles are expressed in.
pub const GRID: f32 = 16.0;

/// Frame stroke thickness in grid units.
const T: f32 = 1.5;
const L: f32 = 1.0;
const R: f32 = 15.0;
const TOP: f32 = 2.5;
const BOT: f32 = 13.5;
const MID_X: f32 = 8.0;
const MID_Y: f32 = 8.0;
const HALF: f32 = T / 2.0;

/// Axis-aligned filled rectangle `[x0, y0, x1, y1]` in grid units.
pub type IconRect = [f32; 4];

const FRAME: [IconRect; 4] = [
    [L, TOP, R, TOP + T],
    [L, BOT - T, R, BOT],
    [L, TOP, L + T, BOT],
    [R - T, TOP, R, BOT],
];
const VERTICAL: IconRect = [MID_X - HALF, TOP, MID_X + HALF, BOT];
const HORIZONTAL: IconRect = [L, MID_Y - HALF, R, MID_Y + HALF];

const SPLIT_RIGHT: [IconRect; 5] = [FRAME[0], FRAME[1], FRAME[2], FRAME[3], VERTICAL];
const SPLIT_DOWN: [IconRect; 5] = [FRAME[0], FRAME[1], FRAME[2], FRAME[3], HORIZONTAL];
const ZOOM: [IconRect; 5] = [
    FRAME[0],
    FRAME[1],
    FRAME[2],
    FRAME[3],
    [4.5, 5.5, 11.5, 10.5],
];
const EQUALIZE: [IconRect; 6] = [FRAME[0], FRAME[1], FRAME[2], FRAME[3], VERTICAL, HORIZONTAL];

/// A pane-related menu glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// Native menu and egui each use a subset; non-macOS builds skip the native one.
#[allow(dead_code)]
pub enum PaneIcon {
    /// Frame with a vertical divider: the new pane opens on the right.
    SplitRight,
    /// Frame with a horizontal divider: the new pane opens below.
    SplitDown,
    /// Frame with a filled center: the focused pane fills the tab.
    Zoom,
    /// Frame with both dividers: panes share space evenly.
    Equalize,
}

impl PaneIcon {
    /// Filled rectangles that make up the glyph, in `0..GRID` units.
    pub fn rects(self) -> &'static [IconRect] {
        match self {
            Self::SplitRight => &SPLIT_RIGHT,
            Self::SplitDown => &SPLIT_DOWN,
            Self::Zoom => &ZOOM,
            Self::Equalize => &EQUALIZE,
        }
    }

    /// Rasterize into a `px` x `px` RGBA bitmap: black with coverage as alpha
    /// (exact area coverage per pixel, so edges antialias). Zero `px` gives an
    /// empty buffer.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn rasterize(self, px: u32) -> Vec<u8> {
        let n = px as usize;
        let scale = px as f32 / GRID;
        let mut coverage = vec![0.0f32; n * n];
        for r in self.rects() {
            let [x0, y0, x1, y1] = r.map(|v| v * scale);
            let (ix0, ix1) = (x0.floor().max(0.0) as usize, (x1.ceil() as usize).min(n));
            let (iy0, iy1) = (y0.floor().max(0.0) as usize, (y1.ceil() as usize).min(n));
            for y in iy0..iy1 {
                let dy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).max(0.0);
                for x in ix0..ix1 {
                    let dx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).max(0.0);
                    let cell = &mut coverage[y * n + x];
                    *cell = (*cell + dx * dy).min(1.0);
                }
            }
        }
        let mut rgba = Vec::with_capacity(n * n * 4);
        for c in coverage {
            rgba.extend_from_slice(&[0, 0, 0, (c * 255.0).round() as u8]);
        }
        rgba
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [PaneIcon; 4] = [
        PaneIcon::SplitRight,
        PaneIcon::SplitDown,
        PaneIcon::Zoom,
        PaneIcon::Equalize,
    ];

    fn alpha(icon: PaneIcon, px: u32, x: u32, y: u32) -> u8 {
        icon.rasterize(px)[((y * px + x) * 4 + 3) as usize]
    }

    #[test]
    fn rasterize_has_rgba_size_and_black_pixels() {
        for icon in ALL {
            let bitmap = icon.rasterize(32);
            assert_eq!(bitmap.len(), 32 * 32 * 4);
            assert!(bitmap.chunks(4).all(|p| p[..3] == [0, 0, 0]));
            assert!(bitmap.chunks(4).any(|p| p[3] == 255), "{icon:?} has ink");
            assert!(bitmap.chunks(4).any(|p| p[3] == 0), "{icon:?} has gaps");
        }
        assert!(PaneIcon::Zoom.rasterize(0).is_empty());
    }

    #[test]
    fn rectangles_stay_inside_the_design_grid() {
        for icon in ALL {
            for [x0, y0, x1, y1] in icon.rects() {
                assert!(*x0 >= 0.0 && *y0 >= 0.0 && *x1 <= GRID && *y1 <= GRID);
                assert!(x0 < x1 && y0 < y1);
            }
        }
    }

    #[test]
    fn dividers_distinguish_right_from_down() {
        // At 32px each grid unit is two pixels: the divider center is x/y 16.
        // Inside the frame, away from the other axis' divider.
        assert_eq!(alpha(PaneIcon::SplitRight, 32, 16, 10), 255);
        assert_eq!(alpha(PaneIcon::SplitRight, 32, 8, 16), 0);
        assert_eq!(alpha(PaneIcon::SplitDown, 32, 8, 16), 255);
        assert_eq!(alpha(PaneIcon::SplitDown, 32, 16, 10), 0);
        // Equalize has both; zoom has neither but a filled center.
        assert_eq!(alpha(PaneIcon::Equalize, 32, 16, 10), 255);
        assert_eq!(alpha(PaneIcon::Equalize, 32, 8, 16), 255);
        assert_eq!(alpha(PaneIcon::Zoom, 32, 16, 16), 255);
        assert_eq!(alpha(PaneIcon::Zoom, 32, 8, 16), 0);
    }

    #[test]
    fn glyphs_are_distinct_and_deterministic() {
        for (i, a) in ALL.iter().enumerate() {
            assert_eq!(a.rasterize(32), a.rasterize(32));
            for b in &ALL[i + 1..] {
                assert_ne!(a.rasterize(32), b.rasterize(32), "{a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn edges_antialias_by_area() {
        // Frame top edge spans y 2.5..4.0 -> at 16px, row 2 is half covered.
        assert_eq!(alpha(PaneIcon::SplitRight, 16, 3, 2), 128);
        assert_eq!(alpha(PaneIcon::SplitRight, 16, 3, 3), 255);
    }
}
