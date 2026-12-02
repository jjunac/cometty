//! Text buffer shaping (cosmic-text lines from grid cells).

use std::collections::HashMap;

use cosmic_text::{
    Attrs, AttrsList, Buffer, BufferLine, Family, FeatureTag, FontFeatures, FontSystem, LineEnding,
    Metrics, Shaping, Style, Weight, Wrap,
};

use crate::grid::Cell;

use super::Renderer;

pub(crate) fn font_family(name: &str) -> Family<'_> {
    match name.trim().to_ascii_lowercase().as_str() {
        "sans" | "sans-serif" => Family::SansSerif,
        "serif" => Family::Serif,
        "cursive" => Family::Cursive,
        "fantasy" => Family::Fantasy,
        "" | "monospace" => Family::Monospace,
        _ => Family::Name(name.trim()),
    }
}

/// Resolve generic monospace once, not through the expensive generic fallback
/// iterator on every shaped run. Explicit names remain names, including absent
/// ones: cosmic-text still supplies its full complex-script/emoji fallback.
pub(crate) fn resolved_font_name(fonts: &FontSystem, name: &str) -> String {
    if font_family(name) != Family::Monospace {
        return name.trim().into();
    }
    let installed = |name: &str| {
        fonts
            .db()
            .faces()
            .any(|face| face.monospaced && face.families.iter().any(|(n, _)| n == name))
    };
    let generic = fonts.db().family_name(&Family::Monospace);
    if installed(generic) {
        return generic.into();
    }
    #[cfg(target_os = "macos")]
    let preferred = ["Menlo", "Monaco"];
    #[cfg(target_os = "windows")]
    let preferred = ["Consolas", "Cascadia Mono", "Courier New"];
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let preferred = ["DejaVu Sans Mono", "Noto Sans Mono", "Liberation Mono"];
    if let Some(name) = preferred.into_iter().find(|name| installed(name)) {
        return name.into();
    }
    // Stable selection when the platform's usual fonts aren't installed.
    fonts
        .db()
        .faces()
        .filter(|face| face.monospaced && !face.post_script_name.contains("Emoji"))
        .flat_map(|face| face.families.iter().map(|(name, _)| name.as_str()))
        .min()
        .unwrap_or("monospace")
        .into()
}

pub(crate) fn configure_shaping_cache(fonts: &mut FontSystem) {
    fonts.shape_run_cache.set_limits(512, 2 * 1024 * 1024);
}

/// Terminal shaping features: no ligatures/kerning across grid columns.
/// Advanced shaping stays on (fallback fonts, emoji, complex clusters), but
/// `liga`/`clig`/`calt`/`dlig`/`kern` would merge or shift neighbouring
/// cells (e.g. `...` ligating, `->` arrows), breaking column alignment.
pub(crate) fn terminal_font_features() -> FontFeatures {
    let mut f = FontFeatures::new();
    f.disable(FeatureTag::KERNING);
    f.disable(FeatureTag::STANDARD_LIGATURES);
    f.disable(FeatureTag::CONTEXTUAL_LIGATURES);
    f.disable(FeatureTag::CONTEXTUAL_ALTERNATES);
    f.disable(FeatureTag::DISCRETIONARY_LIGATURES);
    f
}

const MAX_SINGLE_ADVANCES: usize = 4096;
const MAX_CLUSTER_ADVANCES: usize = 1024;
const MAX_CLUSTER_KEY_BYTES: usize = 128 * 1024;
const MAX_CLUSTER_BYTES: usize = 512;
const MAX_SCRATCH_CLUSTERS: usize = 4096;

type Advance = (f32, usize);

/// Natural advances depend on text, weight/style and the font/metrics
/// generation. `clear` starts a new generation on every font/metrics change.
/// Separate style maps allow borrowed `&str` lookups without allocating keys.
/// At capacity we retire a whole cache generation, rather than maintaining
/// a per-cell LRU. Oversized clusters are measured but never retained.
#[derive(Default)]
pub(crate) struct AdvanceCache {
    single: HashMap<(char, bool, bool), Advance>,
    clusters: [HashMap<Box<str>, Advance>; 4],
    cluster_entries: usize,
    key_bytes: usize,
    measurement: Option<Buffer>,
    descriptors: Vec<ClusterDesc>,
}

impl AdvanceCache {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn clear(&mut self) {
        self.single.clear();
        self.clear_clusters();
        self.measurement = None;
    }

    fn clear_clusters(&mut self) {
        for map in &mut self.clusters {
            map.clear();
        }
        self.cluster_entries = 0;
        self.key_bytes = 0;
    }

    fn insert_cluster(&mut self, style: usize, cluster: &str, advance: Advance) {
        if cluster.len() > MAX_CLUSTER_BYTES {
            return;
        }
        if self.cluster_entries == MAX_CLUSTER_ADVANCES
            || self.key_bytes + cluster.len() > MAX_CLUSTER_KEY_BYTES
        {
            self.clear_clusters();
        }
        if self.clusters[style]
            .insert(cluster.into(), advance)
            .is_none()
        {
            self.cluster_entries += 1;
            self.key_bytes += cluster.len();
        }
    }
}

struct ClusterDesc {
    col: usize,
    start: usize,
    end: usize,
    spacing: f32,
}

/// Fixed-cell shaping inputs. Grouped so shaping helpers stay under the
/// clippy arg limit (see `ScrollCtx`/`HighlightCtx` in `renderer::mod`).
pub(crate) struct NormCtx<'a> {
    pub cell_width: f32,
    pub font_size: f32,
    pub line_height: f32,
    pub family: Family<'a>,
    pub features: FontFeatures,
    pub font_system: &'a mut FontSystem,
    pub cache: &'a mut AdvanceCache,
}

fn measure_cluster(cluster: &str, bold: bool, italic: bool, ctx: &mut NormCtx<'_>) -> (f32, usize) {
    crate::perf::add(crate::perf::Metric::AdvanceMiss, 1);
    let weight = if bold { Weight::BOLD } else { Weight::NORMAL };
    let style = if italic { Style::Italic } else { Style::Normal };
    let attrs = Attrs::new()
        .family(ctx.family)
        .weight(weight)
        .style(style)
        .font_features(ctx.features.clone());
    let (font_size, line_height) = (ctx.font_size, ctx.line_height);
    let metrics = Metrics::new(font_size, line_height);
    let mut buf = ctx
        .cache
        .measurement
        .take()
        .unwrap_or_else(|| Buffer::new(ctx.font_system, metrics));
    buf.set_metrics(metrics);
    buf.set_wrap(Wrap::None);
    buf.set_size(Some(800.0), Some(600.0));
    let attrs = AttrsList::new(&attrs);
    if let Some(line) = buf.lines.first_mut() {
        // Keep cosmic-text's shaping/layout storage across cache misses.
        line.set_text(cluster, LineEnding::None, attrs);
    } else {
        buf.lines.push(BufferLine::new(
            cluster.to_string(),
            LineEnding::None,
            attrs,
            Shaping::Advanced,
        ));
    }
    let result = buf
        .line_layout(ctx.font_system, 0)
        .and_then(|ls| ls.first().map(|l| (l.w, l.glyphs.len())))
        .unwrap_or((font_size * 0.6, 1));
    if cluster.len() <= MAX_CLUSTER_BYTES {
        ctx.cache.measurement = Some(buf);
    }
    result
}

fn cached_advance(cluster: &str, bold: bool, italic: bool, ctx: &mut NormCtx<'_>) -> (f32, usize) {
    let mut chars = cluster.chars();
    if let Some(ch) = chars.next()
        && chars.next().is_none()
    {
        let key = (ch, bold, italic);
        if let Some(&hit) = ctx.cache.single.get(&key) {
            return hit;
        }
        let m = measure_cluster(cluster, bold, italic, ctx);
        if ctx.cache.single.len() == MAX_SINGLE_ADVANCES {
            ctx.cache.single.clear();
        }
        ctx.cache.single.insert(key, m);
        return m;
    }
    let style = usize::from(bold) | (usize::from(italic) << 1);
    if let Some(&hit) = ctx.cache.clusters[style].get(cluster) {
        return hit;
    }
    let m = measure_cluster(cluster, bold, italic, ctx);
    ctx.cache.insert_cluster(style, cluster, m);
    m
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;

pub(crate) fn build_buffer_lines(
    rows: &[Vec<Cell>],
    theme: &crate::theme::Theme,
    ctx: &mut NormCtx<'_>,
) -> Vec<BufferLine> {
    rows.iter()
        .map(|row| build_buffer_line(row, theme, ctx))
        .collect()
}

/// Shape a single grid row into a cosmic-text line.
///
/// Cluster leads become glyphs (wide continuations occupy a column but no
/// glyphs; rect-painted block elements shape as spaces); every cluster is
/// advance-normalized to its cell width via `letter_spacing`, and attr
/// spans split on effective fg + bold + italic + spacing. Decorations
/// (underline/strike/overline) paint via bg quads, never text spans.
pub(crate) fn build_buffer_line(
    row_cells: &[Cell],
    theme: &crate::theme::Theme,
    ctx: &mut NormCtx<'_>,
) -> BufferLine {
    // Find the last non-space lead before allocating; block elements shape
    // as spaces too. Preserve the existing all-whitespace-line fallback.
    let drawn = |cell: &Cell| {
        cell.width == 1 && cell.extra.is_none() && super::blocks::is_drawable(cell.ch)
    };
    let space = |cell: &Cell| {
        drawn(cell) || (cell.ch == ' ' && cell.extra.as_deref().is_none_or(str::is_empty))
    };
    let end = row_cells
        .iter()
        .rposition(|cell| cell.width != 0 && !space(cell))
        .map_or(0, |col| col + 1);
    let cells = &row_cells[..end];
    let bytes = cells
        .iter()
        .filter(|c| c.width != 0)
        .map(|c| {
            if drawn(c) {
                1
            } else {
                c.ch.len_utf8() + c.extra.as_deref().map_or(0, str::len)
            }
        })
        .sum::<usize>();
    let mut line_text = String::with_capacity(bytes.max(1));
    let mut clusters = std::mem::take(&mut ctx.cache.descriptors);
    clusters.clear();
    for (col, cell) in cells.iter().enumerate() {
        if cell.width == 0 {
            continue;
        }
        // Block elements are painted by the renderer as cell-sized rects
        // (see `renderer::blocks`); shape a space in their place so the
        // font's shorter line box can't leave gaps between rows.
        let start = line_text.len();
        if drawn(cell) {
            line_text.push(' ');
        } else {
            line_text.push(cell.ch);
            if let Some(extra) = &cell.extra {
                line_text.push_str(extra);
            }
        }
        clusters.push(ClusterDesc {
            col,
            start,
            end: line_text.len(),
            spacing: 0.0,
        });
    }
    if line_text.trim().is_empty() {
        line_text.clear();
        line_text.push(' ');
        clusters.clear();
    }
    // Per-cluster advance normalization: pad (or shrink) every cluster
    // to exactly `span_cells * cell_width` via `letter_spacing`, so a
    // narrow `·` and a wide `■` both occupy one column and trailing text
    // never shifts. Both single- and multi-character naturals are cached.
    let cell_width = ctx.cell_width;
    let font_size = ctx.font_size;
    for cluster in &mut clusters {
        let cell = &row_cells[cluster.col];
        let span_cells = cell.width.max(1) as f32;
        let target = span_cells * cell_width;
        let (natural, n_glyphs) = cached_advance(
            &line_text[cluster.start..cluster.end],
            cell.bold,
            cell.italic,
            ctx,
        );
        let n = n_glyphs.max(1) as f32;
        let mut spacing = (target - natural) / (n * font_size);
        if !spacing.is_finite() {
            // Bitmap fallbacks (e.g. macOS `GB18030Bitmap`) can shape to
            // inf; leave the advance alone rather than poisoning spans.
            spacing = 0.0;
        }
        if spacing.abs() < 1e-9 {
            spacing = 0.0;
        }
        cluster.spacing = spacing;
    }
    // Borrow the shared shaping inputs for span building; the exclusive
    // font-system/cache borrows ended with the measuring loop above.
    let (family, features) = (ctx.family, ctx.features.clone());
    let default_attrs = Attrs::new().family(family).font_features(features.clone());
    // Default attrs use the theme foreground; per-cell spans below
    // override with effective (inverse + dim) colors.
    let mut attrs_list = AttrsList::new(&default_attrs);
    // Attr spans keyed by grid column so bold/color follow cells, not
    // characters: a ZWJ cluster is many chars but one cell.
    // Decorations (underline/strike/overline) paint via bg quads, so
    // text spans split on effective fg + bold + italic + spacing.
    let mut i = 0usize;
    while i < clusters.len() {
        let cluster = &clusters[i];
        let cell = &row_cells[cluster.col];
        let eff_fg = cell.effective_fg(theme);
        let color = eff_fg.as_glyphon_color();
        let weight = if cell.bold {
            Weight::BOLD
        } else {
            Weight::NORMAL
        };
        let style = if cell.italic {
            Style::Italic
        } else {
            Style::Normal
        };
        let spacing = cluster.spacing;
        let attrs = Attrs::new()
            .family(family)
            .color(color)
            .weight(weight)
            .style(style)
            .font_features(features.clone())
            .letter_spacing(spacing);
        let start_byte = cluster.start;
        let mut j = i + 1;
        while j < clusters.len() {
            let c2 = &row_cells[clusters[j].col];
            let same = c2.effective_fg(theme) == eff_fg
                && c2.bold == cell.bold
                && c2.italic == cell.italic
                && clusters[j].spacing.to_bits() == spacing.to_bits();
            if !same {
                break;
            }
            j += 1;
        }
        attrs_list.add_span(start_byte..clusters[j - 1].end, &attrs);
        i = j;
    }
    if clusters.capacity() <= MAX_SCRATCH_CLUSTERS {
        ctx.cache.descriptors = clusters;
    }
    BufferLine::new(line_text, LineEnding::None, attrs_list, Shaping::Advanced)
}

/// Hash of everything that shapes a row's text line: cluster text
/// (`ch`/`extra`, minus wide continuations), per-cell width, bold/italic
/// (weight/style + measured advances), and the effective foreground (span
/// colors). Underline/strike/overline/hyperlink paint via bg quads from
/// the live grid, so they are deliberately excluded: a row whose only
/// change is a decoration keeps its layout.
pub(crate) fn row_text_hash(row: &[Cell], theme: &crate::theme::Theme) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for cell in row {
        // Wide continuations are skipped by shaping entirely (no glyphs,
        // no spans), so their contents must not invalidate the line.
        if cell.width == 0 {
            continue;
        }
        cell.ch.hash(&mut h);
        cell.extra.as_deref().hash(&mut h);
        cell.width.hash(&mut h);
        cell.bold.hash(&mut h);
        cell.italic.hash(&mut h);
        let fg = cell.effective_fg(theme);
        fg.r.hash(&mut h);
        fg.g.hash(&mut h);
        fg.b.hash(&mut h);
    }
    h.finish()
}

/// Diff `rows` against cached per-row hashes: `None` means the row count
/// changed and the caller must fully rebuild; otherwise the indices of
/// rows whose shaped text differs (hashes updated in place, so repeating
/// the call with the same rows yields an empty vec).
pub(crate) fn diff_rows(
    hashes: &mut [u64],
    rows: &[impl AsRef<[Cell]>],
    theme: &crate::theme::Theme,
) -> Option<Vec<usize>> {
    if hashes.len() != rows.len() {
        return None;
    }
    let mut changed = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let h = row_text_hash(row.as_ref(), theme);
        if h != hashes[i] {
            hashes[i] = h;
            changed.push(i);
        }
    }
    Some(changed)
}

impl Renderer {
    /// Shape pane `id`'s rows into its slot's buffer under the slot's theme.
    /// Records `version` as shaped and bumps the slot's revision only when any
    /// shaped line/layout input was replaced, so presentation-only grid
    /// changes never invalidate prepared GPU glyph instances.
    pub(crate) fn rebuild_pane_text(&mut self, id: u64, version: u64, rows: &[Vec<Cell>]) -> bool {
        let Some(slot) = self.slots.get_mut(&id) else {
            return false;
        };
        slot.last_version = version;
        let theme = slot.theme;
        // Partial path: a matching hash count means metrics, theme, and
        // size are unchanged too (every change to those clears the hashes),
        // so only re-shape rows whose text hash moved. Typing touches one
        // line; unchanged lines keep their layout. A count mismatch (first
        // frame, resize, scrollback growth) takes the full path below.
        if let Some(changed) = diff_rows(&mut slot.hashes, rows, &theme) {
            let text_changed = !changed.is_empty();
            if !changed.is_empty() {
                crate::perf::add(crate::perf::Metric::ShapedRows, changed.len());
                // Shared shaping inputs (family/features resolved once).
                let family = font_family(&self.resolved_font);
                let features = terminal_font_features();
                let (cell_width, font_size, line_height) =
                    (self.cell_width, self.font_size, self.line_height);
                for i in changed {
                    let line = {
                        let mut ctx = NormCtx {
                            cell_width,
                            font_size,
                            line_height,
                            family,
                            features: features.clone(),
                            font_system: &mut self.font_system,
                            cache: &mut self.advance_cache,
                        };
                        build_buffer_line(&rows[i], &theme, &mut ctx)
                    };
                    // `ctx` (and its font-system/cache borrows) ends here;
                    // the buffer mutation below no longer aliases it.
                    slot.buffer.lines[i] = line;
                    slot.buffer.line_layout(&mut self.font_system, i);
                }
                slot.revision = slot.revision.wrapping_add(1);
            }
            return text_changed;
        }
        // Full path: reshape every line and re-sync the hash cache.
        crate::perf::add(crate::perf::Metric::ShapedRows, rows.len());
        let metrics = Metrics::new(self.font_size, self.line_height);
        slot.buffer.set_metrics(metrics);
        // Fixed-cell advances come from per-span `letter_spacing` (see
        // `build_buffer_lines`); cosmic-text's `monospace_width` rounding
        // only quantizes to a sub-pixel grid and must stay off.
        slot.buffer.set_monospace_width(None);
        // Shared shaping inputs (family/features resolved once per rebuild).
        let family = font_family(&self.resolved_font);
        let features = terminal_font_features();
        let (cell_width, font_size, line_height) =
            (self.cell_width, self.font_size, self.line_height);
        let mut ctx = NormCtx {
            cell_width,
            font_size,
            line_height,
            family,
            features,
            font_system: &mut self.font_system,
            cache: &mut self.advance_cache,
        };
        let lines = build_buffer_lines(rows, &theme, &mut ctx);
        // `ctx` (and its font-system/cache borrows) ends here; the buffer
        // mutation below no longer aliases it.
        slot.buffer.lines.clear();
        for line in lines {
            slot.buffer.lines.push(line);
        }
        slot.buffer
            .set_size(Some(slot.size.0 as f32), Some(slot.size.1 as f32));
        // `lines` was mutated directly, bypassing `Buffer`'s dirty flags, so
        // `shape_until_scroll` alone would early-return via `resolve_dirty`.
        // Lay out each line explicitly so `TextRenderer::prepare` finds glyphs.
        let n = slot.buffer.lines.len();
        for i in 0..n {
            slot.buffer.line_layout(&mut self.font_system, i);
        }
        // Keep wrap mode pinned (Buffer::new defaults could change).
        slot.buffer.set_wrap(Wrap::None);
        slot.hashes = rows.iter().map(|row| row_text_hash(row, &theme)).collect();
        slot.revision = slot.revision.wrapping_add(1);
        true
    }
}
