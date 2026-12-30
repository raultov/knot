//! The type of what a chain of calls gives, as far as the names in it tell.
//!
//! Most types write what their methods return (see `told.rs`). A builder whose
//! methods return any of its subtypes, or are made by an annotation, is told by
//! convention: in `Request.builder().url(…).build()`, `url` is a method of
//! the `Builder` of `Request`, gives that builder back, and `build` a
//! `Request`.

use super::calls::{Language, lookup_in_type_hierarchy};
use super::context::{ResolutionContext, simple_type_name};
use super::named_types::{member_type, seen_type};
use super::projects::SeenType;

/// The methods giving a builder of the type declaring them.
const MAKERS: [&str; 4] = ["builder", "mutate", "newBuilder", "toBuilder"];

/// The functions of Kotlin giving back the value they are called on.
pub(super) const SCOPE_FUNCTIONS: [&str; 4] = ["also", "apply", "takeIf", "takeUnless"];

pub(super) fn is_builder(fqn: &str) -> bool {
    simple_type_name(fqn).ends_with("Builder")
}

/// The type of what `method` gives, called on a value of the type `current`,
/// a type of a file in `language`.
pub(super) fn given_by<'a>(
    current: SeenType<'a>,
    method: &str,
    language: Language,
    ctx: &'a ResolutionContext<'_>,
) -> Option<SeenType<'a>> {
    let has = |method| lookup_in_type_hierarchy(current, method, ctx);
    let builds = is_builder(current.fqn);
    if language == Language::Kotlin && SCOPE_FUNCTIONS.contains(&method) {
        Some(current)
    } else if !builds && MAKERS.contains(&method) {
        builder_of(current, ctx)
    } else if builds && method == "build" {
        built_by(current, ctx)
    } else if builds && !method.starts_with("get") && has(method).is_some() {
        Some(current)
    } else {
        None
    }
}

/// `a.Request` → `a.Request.Builder`, or `a.RequestBuilder`.
fn builder_of<'a>(built: SeenType<'a>, ctx: &'a ResolutionContext<'_>) -> Option<SeenType<'a>> {
    let beside = || seen_type(&format!("{}Builder", built.fqn), built.from, ctx);
    member_type(built, "Builder", ctx).or_else(beside)
}

/// `a.Request.Builder`, `a.RequestBuilder` → `a.Request`.
fn built_by<'a>(builder: SeenType<'a>, ctx: &'a ResolutionContext<'_>) -> Option<SeenType<'a>> {
    let built = builder.fqn.strip_suffix("Builder")?.trim_end_matches('.');
    seen_type(built, builder.from, ctx)
}
