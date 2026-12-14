//! Hyperlink and local path model: OSC 8 runs, plain-text URL/path detection,
//! safety guardrails, and opening.
//!
//! Pure, toolkit-free state (like [`crate::search`]) so it stays
//! unit-testable: the grid stores per-cell OSC 8 ids, [`HintView`] projects
//! the link runs of the visible rows for the renderer, and the app resolves
//! clicks against the same helpers.

mod detect;
pub(crate) mod open;
mod path;
#[cfg(test)]
mod tests;
mod types;
mod wrap;

#[allow(unused_imports)]
pub use detect::{
    HintView, detect_links_in_row, detect_urls, detected_link_at, detected_link_at_in_grid,
    detected_link_at_in_grid_with_probe, detected_url_at, hint_runs, trim_url, url_text,
};
#[allow(unused_imports)]
pub use open::{
    FileAction, OpenError, OpenOutcome, custom_file_opener_command, default_open_file_command,
    is_bundle_or_launcher_ext, open, open_command, open_target, plan_file_open,
    reveal_file_command, sanitize_uri,
};
#[allow(unused_imports)]
pub use path::{is_local_file_host, parse_file_uri, parse_location_suffix, resolve_osc8_uri};
#[allow(unused_imports)]
pub use types::{
    DetectedLink, FileTarget, LinkContext, LinkSpan, LinkTarget, MAX_PATH_PROBES, MAX_URI_CHARS,
    Platform, platform,
};
