//! Per-pane render state: shaped text, retained background geometry, and the
//! pane's own vertex buffer.
//!
//! The renderer keeps one [`PaneSlot`] per visible pane, keyed by the pane's
//! session-unique ID. Slots are created on first use, evicted when their pane
//! leaves the frame, and share the renderer's font system, glyph atlas, and
//! advance cache, so N panes cost N shaped buffers (rows x cols of lines),
//! not N font stacks.
use cosmic_text::{Buffer, FontSystem, Metrics, Wrap};

use super::background::{BgGeometry, BgVertex};
use crate::theme::Theme;

/// Initial per-pane vertex capacity (grown/shrunk by `next_bg_capacity`).
const INITIAL_VERTEX_CAPACITY: usize = 1024;

pub(crate) struct PaneSlot {
    /// Shaped text for this pane's rows.
    pub(crate) buffer: Buffer,
    /// Per-row text hashes for the last shaped frame (see
    /// `text::diff_rows`): typing re-shapes only changed lines. Cleared
    /// whenever metrics, theme, or size change.
    pub(crate) hashes: Vec<u64>,
    /// Bumped whenever any shaped line/layout input was replaced; part of the
    /// prepared-glyph key, so presentation-only changes never re-prepare.
    pub(crate) revision: u64,
    /// Snapshot version of the last shaped frame (`u64::MAX` = none).
    pub(crate) last_version: u64,
    /// `Renderer::frame_no` of the last frame that drew this pane.
    pub(crate) last_used: u64,
    /// Theme the hashes were computed under: a dimmed (unfocused) pane and a
    /// focused one hash differently, so a focus change reshapes both.
    pub(crate) theme: Theme,
    /// Size the buffer was last laid out at, in device pixels.
    pub(crate) size: (u32, u32),
    /// Retained cell quads plus this frame's cursor (see `background`).
    pub(crate) bg: BgGeometry,
    pub(crate) vertex_buf: wgpu::Buffer,
    pub(crate) vertex_capacity: usize,
}

impl PaneSlot {
    pub(crate) fn new(
        device: &wgpu::Device,
        font_system: &mut FontSystem,
        metrics: Metrics,
        theme: Theme,
    ) -> Self {
        let mut buffer = Buffer::new(font_system, metrics);
        buffer.set_wrap(Wrap::None);
        Self {
            buffer,
            hashes: Vec::new(),
            revision: 0,
            last_version: u64::MAX,
            last_used: 0,
            theme,
            size: (0, 0),
            bg: BgGeometry::default(),
            vertex_buf: new_vertex_buffer(device, INITIAL_VERTEX_CAPACITY),
            vertex_capacity: INITIAL_VERTEX_CAPACITY,
        }
    }

    /// Shaping inputs changed (metrics, theme, size, scale): no row hash may
    /// be trusted and the next frame must reshape.
    pub(crate) fn reset_shaping(&mut self) {
        self.hashes.clear();
        self.last_version = u64::MAX;
    }

    /// The rows may differ under the same version (a different pane's
    /// content, a tab switch): keep hashes but force a diff and a bg rebuild.
    pub(crate) fn invalidate(&mut self) {
        self.last_version = u64::MAX;
        self.bg.invalidate();
    }
}

pub(crate) fn new_vertex_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("bg verts"),
        size: (capacity * std::mem::size_of::<BgVertex>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}
