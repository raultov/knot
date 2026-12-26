//! The type of what a chain of calls gives, as far as the names in it tell.
//!
//! A file tells the type of the values it makes and that of what its own
//! functions return, not of what those of another file do. A builder is told
//! by convention: in `Request.builder().url(…).build()`, `url` is a method of
//! the `Builder` of `Request`, gives that builder back, and `build` a
//! `Request`.

use super::calls::{CallerScope, Language, lookup_in_type_hierarchy};
use super::context::{ResolutionContext, simple_type_name};
use super::named_types::{NamedType, member_type, named_type, type_of_fqn};

/// The methods giving a builder of the type declaring them.
const MAKERS: [&str; 4] = ["builder", "mutate", "newBuilder", "toBuilder"];

/// The functions of Kotlin giving back the value they are called on.
const SCOPE_FUNCTIONS: [&str; 4] = ["also", "apply", "takeIf", "takeUnless"];

/// The type of what `path` gives, a type and the methods called on it in turn:
/// `Request.builder().url()`.
pub(super) fn type_of_chain(
    path: &str,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<String> {
    let first_call = path.find("()")?;
    let (owner, calls) = path.split_at(path[..first_call].rfind('.')?);
    let NamedType::Indexed(mut current) = named_type(owner, caller, ctx)? else {
        return None;
    };
    for call in calls.split('.').skip(1) {
        let method = call.strip_suffix("()")?;
        let has = |method| lookup_in_type_hierarchy(&current, method, caller.file_path, ctx);
        let builds = simple_type_name(&current).ends_with("Builder");
        current = if caller.language == Language::Kotlin && SCOPE_FUNCTIONS.contains(&method) {
            current
        } else if !builds && MAKERS.contains(&method) {
            builder_of(&current, caller, ctx)?
        } else if builds && method == "build" {
            built_by(&current, ctx)?
        } else if builds && !method.starts_with("get") && has(method).is_some() {
            current
        } else {
            return None;
        };
    }
    Some(current)
}

/// `a.Request` → `a.Request.Builder`, or `a.RequestBuilder`.
fn builder_of(
    built: &str,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<String> {
    member_type(built, "Builder", caller.file_path, ctx).or_else(|| {
        let beside = format!("{built}Builder");
        type_of_fqn(&beside, ctx).map(|_| beside)
    })
}

/// `a.Request.Builder`, `a.RequestBuilder` → `a.Request`.
fn built_by(builder: &str, ctx: &ResolutionContext<'_>) -> Option<String> {
    let built = builder.strip_suffix("Builder")?.trim_end_matches('.');
    type_of_fqn(built, ctx).map(|_| built.to_string())
}
