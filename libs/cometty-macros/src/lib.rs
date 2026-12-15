//! Derives behind cometty's typed Settings metadata.
//!
//! - `#[derive(Settings)]` on a config section struct generates its
//!   `Default` impl and a `crate::settings_meta::Settings` impl whose
//!   `ROWS` table holds one compile-checked fn-pointer accessor per field.
//! - `#[derive(SettingsSections)]` on `Config` generates the sidebar section
//!   enum (`ALL`, `title`) plus typed `visit_section`/`visit_sections`.
//!
//! The generated code names `crate::settings_meta`, so these derives are
//! only meant for the `cometty` crate. See `docs/dev/architecture.md`.

use proc_macro::TokenStream;
use syn::{DeriveInput, parse_macro_input};

mod sections;
mod settings;
mod util;

/// Derive `Default` + `settings_meta::Settings` from `#[setting(...)]`
/// field attributes. See [`settings`] for the accepted keys.
#[proc_macro_derive(Settings, attributes(setting, settings))]
pub fn derive_settings(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    settings::expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derive the sidebar section enum and typed section visitors for `Config`.
#[proc_macro_derive(SettingsSections, attributes(section, settings_sections))]
pub fn derive_settings_sections(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    sections::expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
