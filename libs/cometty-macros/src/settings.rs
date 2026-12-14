//! `#[derive(Settings)]`.
//!
//! Struct attribute: `#[settings(intro = "...")]` (optional section intro).
//!
//! Every field needs `#[setting(...)]`:
//!
//! | key | meaning |
//! | --- | --- |
//! | `default = expr` | required; `String` fields accept `&str` too |
//! | `skip` | no Settings row (with `default` only) |
//! | `label = "..."` | required unless `skip` |
//! | `hint = "..."` | small weak text under the row |
//! | `group = "..."` | consecutive rows with one group collapse together |
//! | `enabled_if = field` | row is disabled unless the `bool` field is set |
//! | `range = a..=b` | required for numeric fields; clamps on load and edit |
//! | `choice = ["a", "b"]` or `choice = CONST` | `String` picker over an array or `[&str; N]` const |
//! | `free` | with `choice`: other values allowed (custom text) |
//! | `non_empty` / `trim` | `String` text repairs |
//! | `key` | single-character shortcut label |
//! | `custom = Variant` | `settings_meta::Custom::Variant(accessor, pair...)` |
//! | `pair = field` | extra accessor passed to a `custom` row |

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::spanned::Spanned;
use syn::{DeriveInput, Expr, Field, Ident, LitStr, Type};

use crate::util::{combine, named_fields};

#[derive(Default)]
struct FieldAttr {
    /// Every key seen, in order, for "not valid here" diagnostics.
    keys: Vec<(&'static str, Span)>,
    skip: bool,
    label: Option<LitStr>,
    hint: Option<LitStr>,
    group: Option<LitStr>,
    default: Option<Expr>,
    range: Option<Expr>,
    choice: Option<Expr>,
    free: bool,
    non_empty: bool,
    trim: bool,
    key: bool,
    custom: Option<Ident>,
    pair: Vec<Ident>,
    enabled_if: Option<Ident>,
}

const KEYS: &[&str] = &[
    "default",
    "skip",
    "label",
    "hint",
    "group",
    "enabled_if",
    "range",
    "choice",
    "free",
    "non_empty",
    "trim",
    "key",
    "custom",
    "pair",
];

impl FieldAttr {
    fn parse(field: &Field) -> syn::Result<Option<Self>> {
        let mut found = None::<Self>;
        for attr in field.attrs.iter().filter(|a| a.path().is_ident("setting")) {
            if found.is_some() {
                return Err(syn::Error::new_spanned(
                    attr,
                    "duplicate #[setting(...)]; merge the keys into one attribute",
                ));
            }
            let mut a = Self::default();
            attr.parse_nested_meta(|meta| {
                let name = KEYS
                    .iter()
                    .copied()
                    .find(|k| meta.path.is_ident(k))
                    .ok_or_else(|| {
                        meta.error(format!(
                            "unknown #[setting] key; expected one of: {}",
                            KEYS.join(", ")
                        ))
                    })?;
                if name != "pair" && a.keys.iter().any(|(k, _)| *k == name) {
                    return Err(meta.error(format!("duplicate `{name}`")));
                }
                a.keys.push((name, meta.path.span()));
                match name {
                    "default" => a.default = Some(meta.value()?.parse()?),
                    "skip" => a.skip = true,
                    "label" => a.label = Some(meta.value()?.parse()?),
                    "hint" => a.hint = Some(meta.value()?.parse()?),
                    "group" => a.group = Some(meta.value()?.parse()?),
                    "enabled_if" => a.enabled_if = Some(meta.value()?.parse()?),
                    "range" => a.range = Some(meta.value()?.parse()?),
                    "choice" => {
                        let choice: Expr = meta.value()?.parse()?;
                        if !matches!(choice, Expr::Array(_) | Expr::Path(_)) {
                            return Err(syn::Error::new_spanned(
                                choice,
                                "`choice` must be an array or a constant path",
                            ));
                        }
                        a.choice = Some(choice);
                    }
                    "free" => a.free = true,
                    "non_empty" => a.non_empty = true,
                    "trim" => a.trim = true,
                    "key" => a.key = true,
                    "custom" => a.custom = Some(meta.value()?.parse()?),
                    "pair" => a.pair.push(meta.value()?.parse()?),
                    _ => unreachable!(),
                }
                Ok(())
            })?;
            found = Some(a);
        }
        Ok(found)
    }

    /// Reject any key outside `allowed`, explaining it is invalid for `what`.
    fn only(&self, allowed: &[&str], what: &str) -> syn::Result<()> {
        combine(
            self.keys
                .iter()
                .filter(|(k, _)| !allowed.contains(k))
                .map(|(k, span)| syn::Error::new(*span, format!("`{k}` is not valid for {what}")))
                .collect(),
        )
    }
}

/// Last path segment of a plain (argument-free) type path, e.g. `f32`.
fn scalar_name(ty: &Type) -> Option<String> {
    let Type::Path(p) = ty else { return None };
    if p.qself.is_some() {
        return None;
    }
    let last = p.path.segments.last()?;
    last.arguments.is_none().then(|| last.ident.to_string())
}

fn numeric_variant(name: &str) -> Option<&'static str> {
    Some(match name {
        "f32" => "F32",
        "f64" => "F64",
        "u8" => "U8",
        "u32" => "U32",
        "u64" => "U64",
        "usize" => "Usize",
        _ => return None,
    })
}

fn opt_lit(lit: &Option<LitStr>) -> TokenStream {
    match lit {
        Some(l) => quote!(::core::option::Option::Some(#l)),
        None => quote!(::core::option::Option::None),
    }
}

/// `fn(&mut Owner) -> &mut Ty` accessor as a nested fn item (not a closure,
/// so the higher-ranked signature never depends on closure inference).
fn getter(owner: &Ident, field: &Ident, ty: &Type) -> TokenStream {
    quote! {{
        fn get(s: &mut #owner) -> &mut #ty {
            &mut s.#field
        }
        get
    }}
}

struct Expanded {
    default: TokenStream,
    row: Option<TokenStream>,
}

fn expand_field(owner: &Ident, field: &Field, all: &[(Ident, Type)]) -> syn::Result<Expanded> {
    let ident = field.ident.as_ref().expect("named field");
    let ty = &field.ty;
    let a = FieldAttr::parse(field)?.ok_or_else(|| {
        syn::Error::new_spanned(
            ident,
            "every Settings field needs #[setting(label = ..., default = ...)] \
             or #[setting(skip, default = ...)]",
        )
    })?;
    let Some(default) = &a.default else {
        return Err(syn::Error::new_spanned(
            ident,
            "missing `default = ...` in #[setting(...)]",
        ));
    };
    let name = scalar_name(ty);
    let default = if name.as_deref() == Some("String") {
        quote!(::std::string::String::from(#default))
    } else {
        quote!(#default)
    };
    if a.skip {
        a.only(&["skip", "default"], "a `skip` field")?;
        return Ok(Expanded { default, row: None });
    }
    let Some(label) = &a.label else {
        return Err(syn::Error::new_spanned(
            ident,
            "missing `label = \"...\"` (or mark the field `skip`)",
        ));
    };
    const COMMON: [&str; 5] = ["default", "label", "hint", "group", "enabled_if"];
    let allow = |extra: &[&str], what: &str| {
        let keys: Vec<&str> = COMMON.iter().chain(extra).copied().collect();
        a.only(&keys, what)
    };
    let sm = quote!(crate::settings_meta);
    let get = getter(owner, ident, ty);
    let widget = if let Some(custom) = &a.custom {
        allow(&["custom", "pair"], "a `custom` setting")?;
        let pairs = a
            .pair
            .iter()
            .map(|p| {
                let (_, pty) = all.iter().find(|(f, _)| f == p).ok_or_else(|| {
                    syn::Error::new_spanned(p, format!("no field `{p}` on `{owner}`"))
                })?;
                Ok(getter(owner, p, pty))
            })
            .collect::<syn::Result<Vec<_>>>()?;
        quote!(#sm::Widget::Custom(#sm::Custom::#custom(#get #(, #pairs)*)))
    } else {
        match name.as_deref() {
            Some(n) if numeric_variant(n).is_some() => {
                allow(&["range"], &format!("a `{n}` setting"))?;
                let Some(range) = &a.range else {
                    return Err(syn::Error::new_spanned(
                        ident,
                        format!("numeric setting `{ident}` needs `range = min..=max`"),
                    ));
                };
                let variant = format_ident!("{}", numeric_variant(n).unwrap());
                quote!(#sm::Widget::#variant(#sm::Num { get: #get, range: #range }))
            }
            Some("bool") => {
                allow(&[], "a `bool` setting")?;
                quote!(#sm::Widget::Flag(#get))
            }
            Some("String") if a.choice.is_some() => {
                allow(&["choice", "free"], "a `choice` setting")?;
                let options = a.choice.as_ref().unwrap();
                let free = a.free;
                quote!(#sm::Widget::Choice { get: #get, options: &#options, free: #free })
            }
            Some("String") if a.key => {
                allow(&["key"], "a `key` setting")?;
                quote!(#sm::Widget::KeyLabel(#get))
            }
            Some("String") => {
                allow(&["non_empty", "trim"], "a text setting")?;
                let (non_empty, trim) = (a.non_empty, a.trim);
                quote!(#sm::Widget::Text { get: #get, non_empty: #non_empty, trim: #trim })
            }
            _ => {
                return Err(syn::Error::new_spanned(
                    ty,
                    "unsupported Settings field type; use `custom = ...` or `skip`",
                ));
            }
        }
    };
    let enabled_if = match &a.enabled_if {
        Some(flag) => quote! {
            ::core::option::Option::Some({
                fn enabled(s: &#owner) -> bool {
                    s.#flag
                }
                enabled
            })
        },
        None => quote!(::core::option::Option::None),
    };
    let (hint, group) = (opt_lit(&a.hint), opt_lit(&a.group));
    Ok(Expanded {
        default,
        row: Some(quote! {
            #sm::Row {
                label: #label,
                hint: #hint,
                group: #group,
                enabled_if: #enabled_if,
                widget: #widget,
            }
        }),
    })
}

fn struct_intro(input: &DeriveInput) -> syn::Result<Option<LitStr>> {
    let mut intro = None;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("settings")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("intro") {
                if intro.is_some() {
                    return Err(meta.error("duplicate `intro`"));
                }
                intro = Some(meta.value()?.parse()?);
                Ok(())
            } else {
                Err(meta.error("unknown #[settings] key; expected `intro`"))
            }
        })?;
    }
    Ok(intro)
}

pub fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let fields = named_fields(input, "Settings")?;
    let owner = &input.ident;
    let all: Vec<(Ident, Type)> = fields
        .iter()
        .map(|f| (f.ident.clone().unwrap(), f.ty.clone()))
        .collect();
    let mut errors = Vec::new();
    let mut inits = Vec::new();
    let mut rows = Vec::new();
    for field in fields {
        match expand_field(owner, field, &all) {
            Ok(e) => {
                let ident = &field.ident;
                let default = e.default;
                inits.push(quote!(#ident: #default));
                rows.extend(e.row);
            }
            Err(e) => errors.push(e),
        }
    }
    let intro = struct_intro(input);
    if let Err(e) = &intro {
        errors.push(e.clone());
    }
    combine(errors)?;
    let intro = opt_lit(&intro?);
    Ok(quote! {
        impl ::core::default::Default for #owner {
            fn default() -> Self {
                Self { #(#inits,)* }
            }
        }

        impl crate::settings_meta::Settings for #owner {
            const INTRO: ::core::option::Option<&'static str> = #intro;
            const ROWS: &'static [crate::settings_meta::Row<Self>] = &[#(#rows),*];
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    fn ok(input: DeriveInput) -> String {
        expand(&input).expect("expands").to_string()
    }

    fn err(input: DeriveInput) -> String {
        expand(&input).expect_err("rejected").to_string()
    }

    #[test]
    fn rows_follow_field_order_with_typed_widgets() {
        let out = ok(parse_quote! {
            #[settings(intro = "Hello")]
            struct S {
                #[setting(label = "Size", range = 6.0..=72.0, default = 14.0, group = "Advanced")]
                size: f32,
                #[setting(label = "Mode", choice = MODES, default = "a", hint = "Pick")]
                mode: String,
                #[setting(label = "On", default = true)]
                on: bool,
                #[setting(label = "Name", trim, default = "x", enabled_if = on)]
                name: String,
                #[setting(skip, default = String::new())]
                legacy: String,
            }
        });
        let pos = |needle: &str| {
            out.find(needle)
                .unwrap_or_else(|| panic!("{needle} in {out}"))
        };
        assert!(pos("Widget :: F32") < pos("Widget :: Choice"));
        assert!(pos("Widget :: Choice") < pos("Widget :: Flag"));
        assert!(pos("Widget :: Flag") < pos("Widget :: Text"));
        assert!(out.contains("options : & MODES"));
        assert!(out.contains("free : false"));
        assert!(out.contains("trim : true"));
        assert!(out.contains("Some (\"Hello\")"));
        assert!(out.contains("Some (\"Advanced\")"));
        assert!(out.contains("fn enabled (s : & S) -> bool { s . on }"));
        // String defaults go through `String::from`; others stay verbatim.
        assert!(out.contains("mode : :: std :: string :: String :: from (\"a\")"));
        assert!(out.contains("size : 14.0"));
        assert!(out.contains("legacy : :: std :: string :: String :: from (String :: new ())"));
        assert!(
            !out.contains("label : \"legacy\""),
            "skip fields get no row"
        );
    }

    #[test]
    fn custom_rows_pass_pair_accessors() {
        let out = ok(parse_quote! {
            struct T {
                #[setting(label = "Dims", custom = DimPair, pair = max, default = 1)]
                min: usize,
                #[setting(skip, default = 1024)]
                max: usize,
            }
        });
        assert!(out.contains("Custom :: DimPair"));
        assert!(out.contains("& mut s . min"));
        assert!(out.contains("& mut s . max"));
    }

    #[test]
    fn choice_accepts_inline_arrays_and_constant_paths() {
        let out = ok(parse_quote! {
            struct S {
                #[setting(label = "Inline", choice = ["a", "b"], free, default = "a")]
                inline: String,
                #[setting(label = "Shared", choice = Mode::NAMES, default = "a")]
                shared: String,
            }
        });
        assert!(out.contains("options : & [\"a\" , \"b\"] , free : true"));
        assert!(out.contains("options : & Mode :: NAMES , free : false"));
        assert!(
            err(parse_quote! {
                struct S {
                    #[setting(label = "Bad", choice = "a", default = "a")]
                    bad: String,
                }
            })
            .contains("`choice` must be an array or a constant path")
        );
    }

    #[test]
    fn rejects_unannotated_and_invalid_fields() {
        assert!(
            err(parse_quote!(
                struct S {
                    a: bool,
                }
            ))
            .contains("every Settings field needs")
        );
        assert!(
            err(parse_quote!(
                struct S {
                    #[setting(label = "A")]
                    a: bool,
                }
            ))
            .contains("missing `default")
        );
        assert!(
            err(parse_quote!(
                struct S {
                    #[setting(default = 1)]
                    a: u8,
                }
            ))
            .contains("missing `label")
        );
        assert!(
            err(parse_quote!(
                struct S {
                    #[setting(label = "A", default = 1)]
                    a: u8,
                }
            ))
            .contains("needs `range")
        );
        assert!(
            err(parse_quote!(
                struct S {
                    #[setting(label = "A", default = true, range = 0..=1)]
                    a: bool,
                }
            ))
            .contains("`range` is not valid for a `bool` setting")
        );
        assert!(
            err(parse_quote!(
                struct S {
                    #[setting(label = "A", default = 1, choice = X, range = 0..=1)]
                    a: u8,
                }
            ))
            .contains("`choice` is not valid")
        );
        assert!(
            err(parse_quote!(
                struct S {
                    #[setting(label = "A", default = 1, bogus)]
                    a: u8,
                }
            ))
            .contains("unknown #[setting] key")
        );
        assert!(
            err(parse_quote!(
                struct S {
                    #[setting(label = "A", default = vec![])]
                    a: Vec<u8>,
                }
            ))
            .contains("unsupported Settings field type")
        );
        assert!(
            err(parse_quote!(
                struct S {
                    #[setting(label = "A", custom = DimPair, pair = nope, default = 1)]
                    a: usize,
                }
            ))
            .contains("no field `nope`")
        );
        assert!(
            err(parse_quote!(
                struct S {
                    #[setting(skip, label = "A", default = 1)]
                    a: usize,
                }
            ))
            .contains("`label` is not valid for a `skip` field")
        );
    }

    #[test]
    fn reports_every_bad_field_at_once() {
        let e = err(parse_quote!(
            struct S {
                a: bool,
                b: bool,
            }
        ));
        assert_eq!(e.matches("every Settings field needs").count(), 1);
        let e = expand(&parse_quote!(
            struct S {
                a: bool,
                b: bool,
            }
        ))
        .unwrap_err();
        assert_eq!(e.into_iter().count(), 2);
    }
}
