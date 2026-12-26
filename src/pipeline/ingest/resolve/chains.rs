//! The type of what a chain of calls gives, as far as the names in it tell.
//!
//! Most types write what their methods return (see `told.rs`). A builder whose
//! methods return any of its subtypes, or are made by an annotation, is told by
//! convention: in `Request.builder().url(…).build()`, `url` is a method of
//! the `Builder` of `Request`, gives that builder back, and `build` a
//! `Request`.

use super::calls::{Language, lookup_in_type_hierarchy};
use super::context::{ResolutionContext, simple_type_name};
use super::named_types::{member_type, type_of_fqn};

/// The methods giving a builder of the type declaring them.
const MAKERS: [&str; 4] = ["builder", "mutate", "newBuilder", "toBuilder"];

/// The functions of Kotlin giving back the value they are called on.
pub(super) const SCOPE_FUNCTIONS: [&str; 4] = ["also", "apply", "takeIf", "takeUnless"];

pub(super) fn is_builder(fqn: &str) -> bool {
    simple_type_name(fqn).ends_with("Builder")
}

/// The type of what `method` gives, called on a value of the type `current`,
/// a type of `file`.
pub(super) fn given_by(
    current: &str,
    method: &str,
    file: &str,
    ctx: &ResolutionContext<'_>,
) -> Option<String> {
    let has = |method| lookup_in_type_hierarchy(current, method, file, ctx);
    let builds = is_builder(current);
    if Language::of_file(file) == Language::Kotlin && SCOPE_FUNCTIONS.contains(&method) {
        Some(current.to_string())
    } else if !builds && MAKERS.contains(&method) {
        builder_of(current, file, ctx)
    } else if builds && method == "build" {
        built_by(current, file, ctx)
    } else if builds && !method.starts_with("get") && has(method).is_some() {
        Some(current.to_string())
    } else {
        None
    }
}

/// `a.Request` → `a.Request.Builder`, or `a.RequestBuilder`.
fn builder_of(built: &str, file: &str, ctx: &ResolutionContext<'_>) -> Option<String> {
    member_type(built, "Builder", file, ctx).or_else(|| {
        let beside = format!("{built}Builder");
        type_of_fqn(&beside, file, ctx).map(|_| beside)
    })
}

/// `a.Request.Builder`, `a.RequestBuilder` → `a.Request`.
fn built_by(builder: &str, file: &str, ctx: &ResolutionContext<'_>) -> Option<String> {
    let built = builder.strip_suffix("Builder")?.trim_end_matches('.');
    type_of_fqn(built, file, ctx).map(|_| built.to_string())
}
