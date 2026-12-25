use std::collections::{HashMap, HashSet, VecDeque};
use uuid::Uuid;

use super::context::{ResolutionContext, simple_type_name};
use super::{module_paths, rust_paths};
use crate::models::{CallIntent, EntityKind, ImportScope};
use crate::pipeline::parser::languages::rust::MODULE_PATH_END;
use crate::pipeline::parser::languages::typescript::DEFAULT_EXPORT;

/// Re-pick the overload of an already resolved method when its arity does
/// not match the call's argument count.
///
/// Overloads share one FQN, so every FQN-keyed lookup returns a single,
/// arbitrary overload (issue #35). The candidates are, in order:
///
/// 1. an overload sharing `fqn_uuid`'s FQN (same class, same name) with
///    exactly the call's arity;
/// 2. when `fqn_uuid`'s declared arity contradicts the call, an overload of
///    that FQN with variable arity (varargs, default parameters);
/// 3. same-named methods of that class's supertypes with the call's arity,
///    nearest first — only in languages where overloads span the class
///    hierarchy (Java, Kotlin, Groovy, C#); elsewhere a subclass method
///    replaces the inherited one whatever its arity.
///
/// Otherwise `fqn_uuid` is kept: a same-name/same-arity method of an
/// unrelated class is never a better answer than the receiver's own method.
pub(crate) fn disambiguate_overload(
    fqn_uuid: Uuid,
    intent: &CallIntent,
    ctx: &ResolutionContext,
) -> Uuid {
    let (Some(arg_count), Some(ac_map)) = (intent.arg_count, ctx.uuid_to_arg_count) else {
        return fqn_uuid;
    };
    if ac_map.get(&fqn_uuid) == Some(&arg_count) {
        return fqn_uuid;
    }
    let Some(fqn) = ctx.uuid_to_fqn.and_then(|fqns| fqns.get(&fqn_uuid)) else {
        return fqn_uuid;
    };
    let matches_arity = |uuid: &Uuid| ac_map.get(uuid) == Some(&arg_count);
    let overloads = overloads_of(fqn, &fqn_uuid, ctx);

    if let Some(&overload) = overloads.iter().find(|u| matches_arity(u)) {
        return overload;
    }
    if ac_map.contains_key(&fqn_uuid)
        && let Some(&variable) = overloads.iter().find(|u| !ac_map.contains_key(u))
    {
        return variable;
    }
    let overloads_span_hierarchy = ctx
        .uuid_to_file
        .get(&fqn_uuid)
        .is_some_and(|file| super::overrides::overloads_span_hierarchy(file));
    if !overloads_span_hierarchy {
        return fqn_uuid;
    }
    inherited_overload(fqn, &intent.method, matches_arity, ctx).unwrap_or(fqn_uuid)
}

/// Every declaration of `fqn` — all of its overloads, by file then line, or
/// just the one the FQN map knows.
pub(crate) fn overloads_of<'a>(
    fqn: &str,
    uuid: &'a Uuid,
    ctx: &'a ResolutionContext,
) -> &'a [Uuid] {
    ctx.fqn_overloads
        .get(fqn)
        .map_or(std::slice::from_ref(uuid), Vec::as_slice)
}

/// The first declaration of `fqn` that code of `caller_file` can call: the
/// maps by FQN hold a single one, that of another language perhaps (issue
/// #205).
pub(super) fn first_callable(
    fqn: &str,
    uuid: &Uuid,
    caller_file: &str,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    overloads_of(fqn, uuid, ctx)
        .iter()
        .find(|uuid| ctx.is_callable_from(uuid, caller_file))
        .copied()
}

/// Breadth-first over the supertypes of the class declaring `method_fqn`:
/// the nearest supertype declaring `method` with a matching overload wins.
/// Several same-named supertypes (in different packages) are ranked by
/// [`pick_deterministic_candidate`].
fn inherited_overload(
    method_fqn: &str,
    method: &str,
    matches_arity: impl Fn(&Uuid) -> bool,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let class_fqn = method_fqn
        .strip_suffix(method)?
        .trim_end_matches(['.', ':']);
    let class_name = simple_type_name(class_fqn);

    let mut visited: HashSet<String> = HashSet::from([class_name.to_string()]);
    let mut queue: VecDeque<String> = VecDeque::from([class_name.to_string()]);
    while let Some(class) = queue.pop_front() {
        let Some(parents) = ctx.extends_map.get(&class) else {
            continue;
        };
        for parent in parents.iter().map(|p| simple_type_name(p)) {
            if !visited.insert(parent.to_string()) {
                continue;
            }
            let suffix_dot = format!(".{parent}.{method}");
            let suffix_colon = format!("::{parent}::{method}");
            let candidates: Vec<(&str, Uuid)> = ctx
                .class_member_index
                .get(&format!("{parent}.{method}"))
                .into_iter()
                .flatten()
                .filter(|(fqn, _)| {
                    fqn == &format!("{parent}.{method}")
                        || fqn.ends_with(&suffix_dot)
                        || fqn.ends_with(&suffix_colon)
                })
                .flat_map(|(fqn, uuid)| {
                    overloads_of(fqn, uuid, ctx)
                        .iter()
                        .filter(|u| matches_arity(u) && !ctx.is_shadowed_dependency(u, parent))
                        .map(move |u| (fqn.as_str(), *u))
                })
                .collect();
            if let Some(uuid) = pick_deterministic_candidate(&candidates, None) {
                return Some(uuid);
            }
            queue.push_back(parent.to_string());
        }
    }
    None
}

/// Disambiguate candidates by scoring each one's FQN against the segments of a
/// chained receiver expression (e.g. `engine.chatter.method`).
///
/// For a receiver like `engine.chatter` and candidates whose FQNs are
/// `llamafactory.webui.chatter.WebChatModel.method` and
/// `llamafactory.model.loader.method`, the first FQN contains the receiver
/// segment `chatter` (score 1) while the second contains nothing (score 0).
/// The unique top-scorer wins; ties fall through to other heuristics.
///
/// Receivers without dots are ignored — the existing same-file / unique-name
/// fallbacks already handle them.
pub(crate) fn disambiguate_by_receiver_chain(
    candidate_uuids: &[Uuid],
    receiver: &str,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    if !receiver.contains('.') {
        return None;
    }
    let uuid_to_fqn = ctx.uuid_to_fqn?;

    let segments: Vec<&str> = receiver
        .split('.')
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "self" && *s != "cls" && *s != "this")
        .collect();
    if segments.is_empty() {
        return None;
    }

    let mut best_score: usize = 0;
    let mut best_uuid: Option<Uuid> = None;
    let mut tied = false;

    for uuid in candidate_uuids {
        let Some(fqn) = uuid_to_fqn.get(uuid) else {
            continue;
        };
        let fqn_segments: Vec<&str> = fqn.split(['.', ':']).collect();
        let score = segments
            .iter()
            .filter(|seg| fqn_segments.contains(seg))
            .count();
        if score == 0 {
            continue;
        }
        match score.cmp(&best_score) {
            std::cmp::Ordering::Greater => {
                best_score = score;
                best_uuid = Some(*uuid);
                tied = false;
            }
            std::cmp::Ordering::Equal => {
                tied = true;
            }
            std::cmp::Ordering::Less => {}
        }
    }

    if tied { None } else { best_uuid }
}

/// Detects receiver expressions that denote a `super` invocation.
///
/// Covers:
/// - Java/Kotlin: `super.method()` → receiver is `"super"`, or a form naming
///   the type it starts from: `"super<Left>"`, `"super@Outer"` (see
///   [`resolve_super_call`]).
/// - Python 3: `super().__init__()` → receiver is `"super()"`.
/// - Python 2 / explicit form: `super(WebChatModel, self).__init__()` →
///   receiver is `"super(WebChatModel, self)"`.
pub(crate) fn is_super_receiver(receiver: &str) -> bool {
    receiver == "super"
        || ["super(", "super<", "super@"]
            .iter()
            .any(|form| receiver.starts_with(form))
}

/// The member `method` of the type `class`, a dependency's never being
/// returned for a type the local repository declares under the same name
/// (issue #34). Unrelated types share an FQN when it holds no module, as in
/// Python and TypeScript: the member the caller's own file declares is the
/// one `self.run()` names there, and the first declared elsewhere (issue
/// #195).
fn lookup_local_fqn(
    class: &str,
    method: &str,
    caller_file_path: &str,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let (fqn, first) = [".", "::"].into_iter().find_map(|separator| {
        let fqn = format!("{class}{separator}{method}");
        let uuid = *ctx.fqn_to_uuid.get(&fqn)?;
        Some((fqn, uuid))
    })?;
    let declared = ctx.callable_from(overloads_of(&fqn, &first, ctx), caller_file_path);
    find_entity_in_same_file(&declared, caller_file_path, ctx.uuid_to_file)
        .or_else(|| declared.first().copied())
        .filter(|uuid| !ctx.is_shadowed_dependency(uuid, class))
}

/// `true` when `needle` occurs in `fqn` as a run of whole FQN segments: each
/// occurrence must start at the beginning of `fqn` or right after a `.` / `:`
/// separator, and end at the end of `fqn` or right before one. So
/// `LookupService.listOptions` matches `com.x.LookupService.listOptions` but
/// neither `com.x.DefaultLookupService.listOptions` nor
/// `com.x.LookupService.listOptionsAsync`.
pub(crate) fn contains_on_segment_boundary(fqn: &str, needle: &str) -> bool {
    let is_separator = |c: char| c == '.' || c == ':';
    fqn.match_indices(needle).any(|(start, matched)| {
        let left_ok = fqn[..start].chars().next_back().is_none_or(is_separator);
        let right_ok = fqn[start + matched.len()..]
            .chars()
            .next()
            .is_none_or(is_separator);
        left_ok && right_ok
    })
}

pub(crate) fn find_entity_in_same_file(
    candidate_uuids: &[Uuid],
    caller_file_path: &str,
    uuid_to_file: &HashMap<Uuid, String>,
) -> Option<Uuid> {
    for &uuid in candidate_uuids {
        if let Some(file_path) = uuid_to_file.get(&uuid)
            && file_path == caller_file_path
        {
            return Some(uuid);
        }
    }
    None
}

/// Rank equally-plausible resolution candidates with a total order and return
/// the winner.
///
/// `HashMap::iter()` / `HashMap::values()` order is randomized per process
/// (`std::collections::hash_map::RandomState`), so a "first match wins" scan
/// over a map emits a different edge target on every run whenever several
/// candidates match at once. Candidates are ranked by:
///
/// 1. same-file locality — a candidate declared in the caller's own file wins
///    outright, which is the criterion [`find_entity_in_same_file`] already
///    establishes elsewhere in this module;
/// 2. the lexicographically smallest FQN;
/// 3. the first one given, reachable when two distinct entities carry the
///    same FQN: the declarations of an FQN always come in the same order
///    ([`overloads_of`]), whereas their UUIDs change with their lines (issue
///    #195).
///
/// `caller_file` is the caller's file path together with the uuid → file map.
/// Pass `None` when same-file locality is not meaningful for the match (a VCL
/// `include` target is a different file from the includer by construction);
/// rule 1 is then skipped and the FQN ordering decides.
///
/// This only picks *which* target an already-decided edge points at. It never
/// changes whether the edge is created: a caller that found at least one
/// candidate keeps resolving to exactly one target.
pub(crate) fn pick_deterministic_candidate(
    candidates: &[(&str, Uuid)],
    caller_file: Option<(&str, &HashMap<Uuid, String>)>,
) -> Option<Uuid> {
    candidates
        .iter()
        .min_by_key(|(fqn, uuid)| {
            let in_caller_file = caller_file.is_some_and(|(file, uuid_to_file)| {
                uuid_to_file.get(uuid).is_some_and(|f| f == file)
            });
            // `!in_caller_file` is `false` for same-file candidates so they
            // sort first.
            (!in_caller_file, *fqn)
        })
        .map(|(_, uuid)| *uuid)
}

/// Kinds whose call is an instantiation: `Foo()` runs `Foo.__init__`.
pub(crate) fn is_constructible_kind(kind: &EntityKind) -> bool {
    matches!(
        kind,
        EntityKind::Class | EntityKind::RustStruct | EntityKind::CStruct | EntityKind::PythonClass
    )
}

/// Redirect a resolved class call UUID to its constructor (`__init__`) when applicable.
///
/// For languages where class instantiation is semantically equivalent to invoking
/// the constructor (Python `Foo()`, etc.), this turns a `(Foo, Calls)` edge into a
/// `(Foo.__init__, Calls)` edge. The redirect is applied **after** resolution so it
/// works for every parser without language-specific changes.
///
/// Only triggers when:
/// 1. `uuid` resolves to a class-like entity (see [`is_constructible_kind`]).
/// 2. The class has an explicit `__init__` method, or one is reachable through
///    the extends-map, however many levels up (issue #106).
///
/// The class may be outside the batch (an unchanged file in an incremental
/// run): its kind and name are read from the graph, so the redirect is the
/// one a `--clean` run makes (issue #103).
///
/// The `__init__` is looked up from the class's FQN, so a nested class
/// (`Outer.Worker`) never takes the `__init__` of a same-named class nested
/// elsewhere (`Other.Worker`, issue #127). The name is the fallback for a
/// class whose FQN is unknown.
///
/// Other intents (`TypeReference`, `ValueReference`, `Extends`, …) are unaffected.
pub(crate) fn redirect_class_call_to_constructor(
    uuid: Uuid,
    caller_file_path: &str,
    ctx: &ResolutionContext,
) -> Uuid {
    let is_class = ctx
        .uuid_to_kind
        .and_then(|kinds| kinds.get(&uuid))
        .is_some_and(is_constructible_kind);
    let Some(class) = ctx
        .uuid_to_fqn
        .and_then(|fqns| fqns.get(&uuid))
        .or_else(|| ctx.uuid_to_name.and_then(|names| names.get(&uuid)))
        .filter(|_| is_class)
    else {
        return uuid;
    };
    lookup_in_type_hierarchy(class, "__init__", caller_file_path, ctx).unwrap_or(uuid)
}

/// The methods the values of std types are called with most: one of these
/// names alone says little of the receiver's type.
const STD_METHODS: &[&str] = &[
    "all",
    "and_then",
    "any",
    "append",
    "as_bytes",
    "as_mut",
    "as_ref",
    "as_str",
    "borrow",
    "borrow_mut",
    "bytes",
    "chain",
    "chars",
    "clear",
    "clone",
    "cloned",
    "cmp",
    "collect",
    "contains",
    "contains_key",
    "copied",
    "count",
    "drain",
    "entry",
    "enumerate",
    "eq",
    "expect",
    "extend",
    "filter",
    "filter_map",
    "find",
    "first",
    "flat_map",
    "flatten",
    "flush",
    "fold",
    "get",
    "get_mut",
    "insert",
    "into",
    "into_iter",
    "is_empty",
    "is_none",
    "is_some",
    "iter",
    "iter_mut",
    "join",
    "keys",
    "last",
    "len",
    "lines",
    "load",
    "lock",
    "map",
    "max",
    "min",
    "next",
    "ok",
    "parse",
    "pop",
    "position",
    "push",
    "push_str",
    "read",
    "recv",
    "remove",
    "replace",
    "retain",
    "rev",
    "send",
    "skip",
    "sort",
    "spawn",
    "split",
    "starts_with",
    "store",
    "sum",
    "swap",
    "take",
    "to_string",
    "to_vec",
    "trim",
    "unwrap",
    "values",
    "wait",
    "write",
    "zip",
];

/// Whether `uuid` is named like a method of std types.
fn is_std_method(uuid: &Uuid, ctx: &ResolutionContext<'_>) -> bool {
    let fqn = ctx.uuid_to_fqn.and_then(|fqns| fqns.get(uuid));
    fqn.is_some_and(|fqn| STD_METHODS.contains(&rust_paths::simple_name(fqn)))
}

/// Whether the receiver of a Rust call is a value (`x`, `self.items`,
/// `Pcm::new()`), not a type (`Pcm`) nor a module path (`util::`).
fn is_rust_value(receiver: &str) -> bool {
    let name = receiver.rsplit(['.', ':']).next().unwrap_or(receiver);
    let is_type = name.starts_with(char::is_uppercase) && name.contains(char::is_lowercase);
    name.ends_with([')', ']']) || !(name.is_empty() || is_type)
}

/// Whether `uuid` is a method of an `impl` block, not a function.
fn is_rust_method(uuid: &Uuid, ctx: &ResolutionContext<'_>) -> bool {
    ctx.uuid_to_kind.and_then(|kinds| kinds.get(uuid)) == Some(&EntityKind::RustMethod)
}

/// Fallback ladder for homonym candidates that share the callee's method name
/// (neither FQN nor receiver lookup matched).
///
/// A function the caller's file cannot call is no candidate (a C `static`
/// one of another file, issue #200).
///
/// When the call's argument count is known, candidates whose declared arity
/// contradicts it are discarded first. Arity only narrows the candidates; it
/// is never evidence on its own: "the only `isEmpty` with one parameter" in
/// a repository is not the target of every `x.isEmpty(y)` (issue #35). Then:
///
/// 1. a same-file candidate;
/// 2. receiver-chain disambiguation (only when a receiver is available);
/// 3. a callee name declared exactly once — for a receiver call from Java or
///    Kotlin, only when the target is visible from the caller's file (see
///    [`visible_from_jvm_caller`], issue #42). The overloads of one method
///    are one declaration ([`is_single_declaration`]): the one matching
///    the call's arity is taken (issue #112).
///
/// Steps 2 and 3 are skipped for a receiver of an external type (see
/// [`is_external_type_receiver`]): `String.valueOf(..)` or a field typed as
/// a library class never binds to a repository method that merely shares
/// the callee's name (issue #32).
///
/// Dependency candidates shadowed by a local type the receiver may denote
/// (see [`receiver_type_names`]) are discarded (issue #34), and the name then
/// no longer counts as declared once: the discarded candidate proves the
/// receiver's real member is not indexed, so the one left over belongs to
/// some other type.
pub(super) fn resolve_homonym_fallback(
    uuids: &[Uuid],
    arg_count: Option<usize>,
    receiver: Option<&str>,
    caller_file_path: &str,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let is_method_call = receiver.is_some() && caller_file_path.ends_with(".rs");
    let named = uuids;
    let mut uuids = ctx.callable_from(named, caller_file_path);
    if is_method_call && receiver.is_some_and(is_rust_value) {
        uuids
            .to_mut()
            .retain(|uuid| !ctx.associated_functions.contains(uuid));
    }
    let uuids: &[Uuid] = &uuids;
    // A private Rust method another module cannot call still tells that the
    // name is that of several methods: which one `x.collect()` calls, with
    // `x` of an unknown type, is as unknown as if they were all public. So
    // does any homonym of a method std types have too.
    let tells_apart = |uuid: &Uuid| {
        let is_method = is_rust_method(uuid, ctx) && !ctx.associated_functions.contains(uuid);
        ctx.is_of_callable_language(uuid, caller_file_path)
            && (is_method || is_std_method(uuid, ctx))
    };
    let hides_methods = is_method_call
        && named
            .iter()
            .any(|uuid| !uuids.contains(uuid) && tells_apart(uuid));
    let declared_arity = |uuid: &Uuid| ctx.uuid_to_arg_count.and_then(|arities| arities.get(uuid));
    let receiver_types = receiver.map(receiver_type_names);
    let unshadowed: Vec<Uuid> = uuids
        .iter()
        .copied()
        .filter(|uuid| {
            !receiver_types.as_ref().is_some_and(|(class, capitalized)| {
                ctx.is_shadowed_dependency(uuid, class)
                    || ctx.is_shadowed_dependency(uuid, capitalized)
            })
        })
        .collect();
    let declared_once =
        is_single_declaration(uuids, ctx) && unshadowed.len() == uuids.len() && !hides_methods;
    let candidates: Vec<Uuid> = unshadowed
        .into_iter()
        .filter(|uuid| match (arg_count, declared_arity(uuid)) {
            (Some(call_arity), Some(&arity)) => arity == call_arity,
            _ => true,
        })
        .collect();

    if let Some(same_file_uuid) =
        find_entity_in_same_file(&candidates, caller_file_path, ctx.uuid_to_file)
    {
        return Some(same_file_uuid);
    }
    if receiver.is_some_and(|r| is_external_type_receiver(r, ctx)) {
        return None;
    }
    if let Some(receiver) = receiver
        && let Some(u) = disambiguate_by_receiver_chain(&candidates, receiver, ctx)
    {
        return Some(u);
    }
    if declared_once {
        return candidates.first().copied().filter(|uuid| {
            receiver.is_none() || visible_from_jvm_caller(uuid, caller_file_path, ctx)
        });
    }
    None
}

/// Whether `uuids`, the entities sharing a callee's name, declare a single
/// thing: one entity, or several of one FQN — the overloads of a method, or
/// a C++ member declared in a header and defined in a source file. An FQN
/// is then as unique a name as a single entity's (issue #112).
fn is_single_declaration(uuids: &[Uuid], ctx: &ResolutionContext) -> bool {
    let fqn = |uuid: &Uuid| ctx.uuid_to_fqn.and_then(|fqns| fqns.get(uuid));
    match uuids {
        [] => false,
        [_] => true,
        [first, rest @ ..] => {
            fqn(first).is_some_and(|declared| rest.iter().all(|u| fqn(u) == Some(declared)))
        }
    }
}

/// Java/Kotlin: whether a method found only by its unique name is visible
/// from the caller's file (issue #42). Its declaring type must be in the
/// caller's package, imported by the file (single-type or on demand) or
/// nested in an imported type; a Kotlin top-level function must be imported
/// or declared in the caller's package. A receiver whose type the parser
/// could not see (`var x = factory()`) otherwise binds to any same-named
/// method of the repository. Other languages carry no import scope and keep
/// the name-only fallback, as does a target outside the batch, whose FQN is
/// unknown.
fn visible_from_jvm_caller(uuid: &Uuid, caller_file_path: &str, ctx: &ResolutionContext) -> bool {
    let is_jvm = std::path::Path::new(caller_file_path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches!(ext, "java" | "kt" | "kts"));
    let (Some(scope), Some(fqn)) = (
        ctx.import_scopes.get(caller_file_path).filter(|_| is_jvm),
        ctx.uuid_to_fqn.and_then(|fqns| fqns.get(uuid)),
    ) else {
        return true;
    };
    let Some((owner, _)) = fqn.rsplit_once('.') else {
        return true;
    };
    // `owner` is `package` itself (a top-level function) or a type of it;
    // a capitalized next segment rules out subpackages.
    let in_package = |package: &str| {
        owner == package
            || owner
                .strip_prefix(package)
                .and_then(|rest| rest.strip_prefix('.'))
                .is_some_and(|rest| rest.starts_with(char::is_uppercase))
    };
    scope.package.as_deref().is_some_and(in_package)
        || scope.wildcards.iter().any(|package| in_package(package))
        || scope.imports.iter().any(|(_, imported)| {
            imported == fqn
                || owner == imported
                || owner
                    .strip_prefix(imported.as_str())
                    .is_some_and(|rest| rest.starts_with('.'))
        })
}

/// `super.m()` / `base.M()` / `super().m()`: the nearest ancestor of the
/// enclosing type declaring `m`, however many levels up (issue #106) — never
/// the enclosing type's own override.
///
/// Java and Kotlin may start from another type, which their parsers write in
/// the receiver (issues #221, #227): `super<Left>` is the supertype named, or
/// the first of several (`super<Left,Right>`) having an `m`, and
/// `super@Outer` the supertypes of the type `Outer` around the call. Java
/// writes a supertype as it does an outer type (`Left.super.m()`): `Left` is
/// one when no type around the call has that name.
fn resolve_super_call(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let receiver = intent.receiver.as_deref()?;
    let named = receiver
        .strip_prefix("super<")
        .and_then(|types| types.strip_suffix('>'));
    if let Some(supertypes) = named {
        return supertypes
            .split(',')
            .filter(|supertype| !supertype.is_empty())
            .find_map(|supertype| resolve_on_named_type(supertype, intent, caller, ctx));
    }
    // The FQN of the type is exact: without parents of its own, it has none
    // of a same-named type's (`super.toString()`).
    let innermost = caller.enclosing_class_fqn.or(caller.enclosing_class);
    let class = match receiver.strip_prefix("super@") {
        Some(named) => {
            let mut around =
                std::iter::successors(innermost, |class| Some(class.rsplit_once('.')?.0));
            let is_named = |class: &&str| {
                class
                    .strip_suffix(named)
                    .is_some_and(|scope| scope.is_empty() || scope.ends_with('.'))
            };
            let Some(outer) = around.find(is_named) else {
                return resolve_on_named_type(named, intent, caller, ctx);
            };
            outer
        }
        None => innermost?,
    };
    parents_of(class, ctx)
        .iter()
        .find_map(|parent| resolve_on_named_type(parent, intent, caller, ctx))
}

/// The caller-side context a call intent is resolved from.
pub(crate) struct CallerScope<'a> {
    pub file_path: &'a str,
    /// Short name of the enclosing type (`PriceAdjuster`).
    pub enclosing_class: Option<&'a str>,
    /// Fully qualified enclosing type when the parser provides it
    /// (`shop::pricing::PriceAdjuster` for Rust methods).
    pub enclosing_class_fqn: Option<&'a str>,
    /// The caller is Rust code: compound receivers are resolved by
    /// [`resolve_rust_compound_receiver_call`].
    pub is_rust: bool,
    /// The caller is an ES module or CommonJS file: receiverless calls obey
    /// file/import visibility instead of repository-global name fallback.
    pub is_javascript: bool,
    /// A receiverless `m()` inside a type may be a method the type inherits
    /// (Java, Kotlin, Groovy, C#): see [`has_implicit_this`].
    pub implicit_this: bool,
}

/// Languages where a receiverless call inside a type looks the method up in
/// the type and its supertypes before anything else, as `this.m()` does
/// (issue #101). Elsewhere a bare `m()` is a free-function call: Rust,
/// Python, JavaScript and TypeScript always spell the receiver.
pub(crate) fn has_implicit_this(file_path: &str) -> bool {
    std::path::Path::new(file_path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| matches!(extension, "java" | "kt" | "kts" | "groovy" | "cs"))
}

/// The key of the caller's enclosing type the hierarchy walk starts from:
/// its FQN when the extends-map knows it under that key (exact, so a
/// same-named type of another namespace is never walked instead), its simple
/// name otherwise.
fn hierarchy_root<'a>(caller: &CallerScope<'a>, ctx: &ResolutionContext) -> Option<&'a str> {
    caller
        .enclosing_class_fqn
        .filter(|fqn| ctx.extends_map.contains_key(*fqn))
        .or(caller.enclosing_class)
}

/// The `extends` parents of `class`, looked up by the name given and, for a
/// qualified or generic one the map does not know (`models.Base`,
/// `Base<T>`), by its simple name. The FQN of an indexed type is exact: one
/// the map does not know has no parents, whatever a same-named type of
/// another package extends (issue #118).
fn parents_of<'a>(class: &str, ctx: &'a ResolutionContext) -> &'a [String] {
    let simple = simple_type_name(class);
    ctx.extends_map
        .get(class)
        .or_else(|| {
            let exact = simple != class && ctx.fqn_to_uuid.contains_key(class);
            (!exact).then(|| ctx.extends_map.get(simple)).flatten()
        })
        .map_or(&[], Vec::as_slice)
}

/// `true` for a receiver the Rust parser renders from a compound expression:
/// `self`, a field path (`self.repo`) or a call chain (`a.b()`, `(expr)`).
/// A plain identifier (`sku`) or type (`Repo`) is not compound.
fn is_rust_compound_receiver(receiver: &str) -> bool {
    receiver == "self" || receiver.contains(['.', '(', '[', '!'])
}

/// A Rust call through a module path (`coreb::util::helper()`): the parser
/// keeps the path as the receiver, `<path>::`, anchored at the crate when
/// it names a module of the caller's crate (issue #150). When the crate the
/// path starts with declares no such name (a crate outside the index), the
/// name lookup runs as for a bare call, unless that crate is the standard
/// library's: `std::thread::spawn` is no `spawn` of the repository.
fn resolve_rust_module_path_call(
    intent: &CallIntent,
    module_path: &str,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let is_std = matches!(rust_paths::crate_of(module_path), "std" | "core" | "alloc");
    resolve_rust_path(&intent.method, module_path, !is_std, caller.file_path, ctx)
}

/// A Rust call through a module path followed by its generic arguments
/// (`coreb::util::parse::<u8>()`, issue #202): it binds as its plain form,
/// except that a path starting with no crate of the index binds only to a
/// function whose FQN ends with it, never by the function's name alone:
/// `serde_yaml::from_str::<T>()` calls no `from_str` of the repository.
pub(crate) fn resolve_rust_generic_path_call(
    function: &str,
    module_path: &str,
    caller_file_path: &str,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let is_indexed = ctx.rust_crates.contains(rust_paths::crate_of(module_path));
    resolve_rust_path(function, module_path, is_indexed, caller_file_path, ctx)
}

/// The function `<module_path><name>`, or the one of that name the path
/// leads to (see [`rust_paths::candidates`]).
fn resolve_rust_path(
    name: &str,
    module_path: &str,
    anywhere: bool,
    caller_file_path: &str,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let path = format!("{module_path}{name}");
    // The path is proof enough that the caller sees the function.
    let exact = ctx.fqn_to_uuid.get(&path).and_then(|uuid| {
        overloads_of(&path, uuid, ctx)
            .iter()
            .find(|uuid| ctx.is_of_callable_language(uuid, caller_file_path))
    });
    if let Some(&uuid) = exact {
        return Some(uuid);
    }
    let fqn_of = |uuid: &Uuid| {
        ctx.uuid_to_fqn
            .and_then(|fqns| fqns.get(uuid))
            .map_or("", String::as_str)
    };
    let named: Vec<(Uuid, &str)> = ctx
        .name_to_uuids
        .get(name)?
        .iter()
        .map(|uuid| (*uuid, fqn_of(uuid)))
        .collect();
    let candidates = rust_paths::candidates(&path, &named, anywhere);
    resolve_homonym_fallback(&candidates, None, None, caller_file_path, ctx)
}

/// `price_rules` → `PriceRules`.
fn snake_to_camel(segment: &str) -> String {
    segment
        .split('_')
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect()
}

/// Resolve a Rust call on a compound receiver from evidence only.
///
/// The receiver's type is unknown without type inference, so the name-only
/// homonym fallback would bind `skus.iter().collect()` or
/// `self.label.as_str()` to whichever user method shares the std method's
/// name (issue #36). Instead:
///
/// - `self` binds to the enclosing type (or its parents) and is terminal;
/// - any other compound receiver binds to `<Type>::<method>` where `Type` is
///   its last path segment in CamelCase — a field or getter named after its
///   type (`self.repo` → `Repo`, `self.price_rules()` → `PriceRules`).
fn resolve_rust_compound_receiver_call(
    intent: &CallIntent,
    receiver: &str,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    if receiver == "self" {
        return resolve_implicit_this_call(intent, caller, ctx);
    }
    let segment = receiver
        .rsplit('.')
        .next()?
        .trim_end_matches("()")
        .trim_end_matches("[]")
        .rsplit("::")
        .next()?;
    if segment.is_empty()
        || segment == "self"
        || !segment.chars().all(|c| c.is_alphanumeric() || c == '_')
    {
        return None;
    }
    let type_name = snake_to_camel(segment);
    let uuid = lookup_method_by_class_and_name(&type_name, &intent.method, caller.file_path, ctx)?;
    Some(disambiguate_overload(uuid, intent, ctx))
}

/// A Rust call on a variable whose type is not written, named after it in
/// more than one word: `index_state.save()` → `IndexState::save`. A one-word
/// name is tried with every language's ([`receiver_type_names`]).
fn resolve_snake_case_receiver_call(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let receiver = intent.receiver.as_deref()?;
    if !caller.is_rust || !receiver.contains('_') {
        return None;
    }
    let type_name = snake_to_camel(receiver);
    lookup_method_by_class_and_name(&type_name, &intent.method, caller.file_path, ctx)
}

fn resolve_implicit_this_call(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let explicit_receiver = match intent.receiver.as_deref() {
        None => false,
        Some("this" | "self") => true,
        Some(_) => return None,
    };

    // The fully qualified enclosing type is exact: it never collides with a
    // same-named type in another module (Rust FQNs are crate-anchored, so the
    // short-name probe below cannot match them).
    if let Some(class_fqn) = caller.enclosing_class_fqn
        && let Some(uuid) = lookup_local_fqn(class_fqn, &intent.method, caller.file_path, ctx)
    {
        return Some(disambiguate_overload(uuid, intent, ctx));
    }

    let enclosing_class = caller.enclosing_class?;
    if let Some(uuid) = lookup_local_fqn(enclosing_class, &intent.method, caller.file_path, ctx) {
        return Some(disambiguate_overload(uuid, intent, ctx));
    }

    // An explicit `self.m()` / `this.m()` names a method of the enclosing
    // type or of one of its supertypes, even when its FQN is
    // module-qualified. Without this the call falls through to the
    // name-only homonym fallback and may bind to a same-named method of
    // another type, or stay unresolved when several types declare it
    // (issue #41). A bare `m()` is covered only where the language makes
    // `this` implicit (issue #101): in Rust it is a free-function call,
    // never a method of the enclosing type.
    if explicit_receiver || caller.implicit_this {
        let root = hierarchy_root(caller, ctx).unwrap_or(enclosing_class);
        return resolve_in_type_hierarchy(root, intent, caller.file_path, ctx);
    }
    None
}

/// Locate `method` declared on a type whose simple (or partially qualified)
/// name is `class_name`: `CatalogProvider` matches
/// `com.api.CatalogProvider.fetchItems` but never
/// `com.impl.HttpCatalogProvider.fetchItems`. A single hash probe on the
/// class/member index replaces a scan over every FQN.
fn lookup_method_by_class_and_name(
    class_name: &str,
    method: &str,
    caller_file_path: &str,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    if let Some(uuid) = lookup_local_fqn(class_name, method, caller_file_path, ctx) {
        return Some(uuid);
    }

    let simple_class = class_name.rsplit(['.', ':']).next()?;
    let entries = ctx
        .class_member_index
        .get(&format!("{simple_class}.{method}"))?;
    let suffix_dot = format!(".{class_name}.{method}");
    let suffix_colon = format!("::{class_name}::{method}");
    let candidates: Vec<(&str, Uuid)> = entries
        .iter()
        .filter(|(fqn, uuid)| {
            (fqn.ends_with(&suffix_dot) || fqn.ends_with(&suffix_colon))
                && !ctx.is_shadowed_dependency(uuid, class_name)
        })
        .filter_map(|(fqn, uuid)| {
            Some((
                fqn.as_str(),
                first_callable(fqn, uuid, caller_file_path, ctx)?,
            ))
        })
        .collect();
    pick_deterministic_candidate(&candidates, Some((caller_file_path, ctx.uuid_to_file)))
}

fn resolve_static_receiver_call(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let receiver = intent.receiver.as_deref()?;
    if !receiver.chars().next().is_some_and(|c| c.is_uppercase()) {
        return None;
    }
    resolve_on_named_type(receiver, intent, caller, ctx)
}

/// The method called on the type the caller's file names `type_name`, or on
/// one of its supertypes.
fn resolve_on_named_type(
    type_name: &str,
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    match pinned_type(type_name, caller.file_path, ctx) {
        Some(TypePin::Indexed(type_fqn)) => {
            resolve_in_type_hierarchy(&type_fqn, intent, caller.file_path, ctx)
        }
        Some(TypePin::External) => None,
        None => resolve_in_type_hierarchy(type_name, intent, caller.file_path, ctx),
    }
}

/// What the caller file's imports and package say about an unqualified,
/// capitalized type name (issue #45).
pub(crate) enum TypePin {
    /// The name denotes this indexed type.
    Indexed(String),
    /// A single-type import binds the name to a type no indexed repository
    /// declares.
    External,
}

/// Java/Kotlin precedence: a single-type import (by name or Kotlin alias),
/// then a type of the caller's own package, then an on-demand import.
/// Same-package and on-demand candidates only count when indexed, since
/// the name may equally come from `java.lang` or another implicit scope.
/// A member type written through its outer type (`Outer.Zeta`) is pinned
/// through the outer type ([`pinned_member_type`], issue #126).
/// `None` when the caller's file carries no imports (other languages) or
/// nothing pins the name, so the name-based lookups apply unchanged.
pub(crate) fn pinned_type(
    name: &str,
    caller_file_path: &str,
    ctx: &ResolutionContext,
) -> Option<TypePin> {
    if let Some((outer, members)) = name.split_once('.') {
        return pinned_member_type(outer, members, caller_file_path, ctx);
    }
    if !is_type_identifier(name) {
        return None;
    }
    let scope = ctx.import_scopes.get(caller_file_path)?;
    if let Some(type_fqn) = scope.imported(name) {
        return Some(if ctx.fqn_to_uuid.contains_key(type_fqn) {
            TypePin::Indexed(type_fqn.to_string())
        } else {
            TypePin::External
        });
    }
    scope
        .implicit_candidates(name)
        .find(|type_fqn| ctx.fqn_to_uuid.contains_key(type_fqn))
        .map(TypePin::Indexed)
}

/// A capitalized identifier: `Outer`, `Zeta`, `Inner$1`.
fn is_type_identifier(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// `Outer.Zeta`: `outer` pinned as a simple name, then `members` looked up
/// as an indexed type under it, so a same-named member type of another
/// package's `Outer` is never taken (issue #126). A member of an external
/// type is external. `None` when a segment is not a type name or the
/// pinned outer type has no such indexed member type ([`member_type`]).
fn pinned_member_type(
    outer: &str,
    members: &str,
    caller_file_path: &str,
    ctx: &ResolutionContext,
) -> Option<TypePin> {
    if !members.split('.').all(is_type_identifier) {
        return None;
    }
    match pinned_type(outer, caller_file_path, ctx)? {
        TypePin::External => Some(TypePin::External),
        TypePin::Indexed(outer_fqn) => {
            member_type(&outer_fqn, members, caller_file_path, ctx).map(TypePin::Indexed)
        }
    }
}

/// The FQN of the type `members` names after the type `outer`, an FQN: one
/// that `outer` declares, inherits (issue #229) or, in Kotlin, holds in its
/// companion object, whose members have the FQN of its own
/// (`Host.Companion.Key` is `qa.Host.Key`).
fn member_type(
    outer: &str,
    members: &str,
    caller_file_path: &str,
    ctx: &ResolutionContext,
) -> Option<String> {
    let kind_of = |uuid: &Uuid| ctx.uuid_to_kind.and_then(|kinds| kinds.get(uuid));
    let is_type = |uuid: &Uuid| kind_of(uuid).is_none_or(EntityKind::is_type_like);
    let declared = format!("{outer}.{members}");
    if ctx.fqn_to_uuid.get(&declared).is_some_and(is_type) {
        return Some(declared);
    }
    let is_companion = |name: &str| {
        let object = ctx.fqn_to_uuid.get(&format!("{outer}.{name}"));
        name == "Companion" || object.and_then(kind_of) == Some(&EntityKind::KotlinCompanionObject)
    };
    let member = match members.split_once('.') {
        Some((object, member)) if is_companion(object) => member,
        Some(_) => return None,
        None => members,
    };
    let found = lookup_in_type_hierarchy(outer, member, caller_file_path, ctx).filter(is_type)?;
    ctx.uuid_to_fqn?.get(&found).cloned()
}

/// Breadth-first over `class` and its `extends` ancestors, so a method
/// inherited from a parent type (e.g. a sub-interface field calling a
/// method declared on its super-interface) still resolves. The nearest
/// declaring type wins.
fn resolve_in_type_hierarchy(
    class: &str,
    intent: &CallIntent,
    caller_file_path: &str,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    lookup_in_type_hierarchy(class, &intent.method, caller_file_path, ctx)
        .map(|uuid| disambiguate_overload(uuid, intent, ctx))
}

/// [`resolve_in_type_hierarchy`] without the overload pick.
fn lookup_in_type_hierarchy(
    class: &str,
    method: &str,
    caller_file_path: &str,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let mut visited: HashSet<&str> = HashSet::from([class]);
    let mut queue: VecDeque<&str> = VecDeque::from([class]);
    while let Some(class_name) = queue.pop_front() {
        if let Some(uuid) =
            lookup_method_by_class_and_name(class_name, method, caller_file_path, ctx)
        {
            return Some(uuid);
        }
        for parent in parents_of(class_name, ctx) {
            if visited.insert(parent.as_str()) {
                queue.push_back(parent.as_str());
            }
        }
    }

    None
}

/// The type names a receiver expression may denote: its last dotted segment
/// (`engine.chatter` → `chatter`) and that segment capitalized (`Chatter`),
/// for receivers named after their type.
fn receiver_type_names(receiver: &str) -> (&str, String) {
    let receiver_class = receiver.rsplit('.').next().map_or(receiver, str::trim);
    let mut chars = receiver_class.chars();
    let capitalized = chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    });
    (receiver_class, capitalized)
}

/// The suffixes of a dotted `receiver` with two segments or more, longest
/// first: `models.Outer.Mid` → `models.Outer.Mid`, `Outer.Mid`. None for a
/// receiver that is not a path of identifiers (`a.b()`, `xs[0].y`).
fn receiver_type_paths(receiver: &str) -> impl Iterator<Item = &str> {
    let is_path = receiver.split('.').all(|segment| {
        !segment.is_empty()
            && segment
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
    });
    std::iter::once(0)
        .chain(receiver.match_indices('.').map(|(dot, _)| dot + 1))
        .map(move |start| &receiver[start..])
        .filter(move |path| is_path && path.contains('.'))
}

/// `true` when the receiver names a type nothing in the loaded repositories
/// declares: its last segment is a capitalized identifier (`String`,
/// `ModelMapper`, `java.util.Objects`, `std::string::String`) and no segment
/// of its path names an indexed entity. Such a type comes from the JDK, the
/// standard library or a third-party package, so its members are not
/// indexed (issue #32). An indexed segment keeps the receiver in the repo:
/// `StringUtils.INSTANCE` is a Kotlin `object` seen from Java. Lowercase
/// receivers carry no type evidence and are not covered.
fn is_external_type_receiver(receiver: &str, ctx: &ResolutionContext) -> bool {
    let name = simple_type_name(receiver);
    let names_type = name.chars().next().is_some_and(char::is_uppercase)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$');
    let path = receiver.split('<').next().unwrap_or(receiver);
    names_type
        && !path
            .split(['.', ':'])
            .any(|segment| ctx.name_to_uuids.contains_key(segment.trim()))
}

fn resolve_receiver_call(
    intent: &CallIntent,
    caller_file_path: &str,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let receiver = intent.receiver.as_ref()?;
    let (receiver_class, capitalized) = receiver_type_names(receiver);
    // A receiver named after a type the caller's file pins (`config` for an
    // imported `com.b.Config`, a field typed `Outer.Zeta` for an imported
    // `com.b.Outer`) binds within that type only: the name-based scan below
    // would mix in same-named types of other packages.
    match pinned_type(receiver, caller_file_path, ctx)
        .or_else(|| pinned_type(&capitalized, caller_file_path, ctx))
    {
        Some(TypePin::Indexed(type_fqn)) => {
            return resolve_in_type_hierarchy(&type_fqn, intent, caller_file_path, ctx);
        }
        Some(TypePin::External) => return None,
        None => {}
    }
    // A dotted receiver names its type by more than its last segment
    // (`models.Outer.Mid`): the longest suffix declaring the method wins,
    // where the last segment alone (`Mid`) also matches a homonym nested in
    // another type (`Other.Mid`, issue #132).
    if let Some(uuid) = receiver_type_paths(receiver).find_map(|path| {
        lookup_method_by_class_and_name(path, &intent.method, caller_file_path, ctx)
    }) {
        return Some(disambiguate_overload(uuid, intent, ctx));
    }
    let shadowed = |uuid: &Uuid| {
        ctx.is_shadowed_dependency(uuid, receiver_class)
            || ctx.is_shadowed_dependency(uuid, &capitalized)
    };

    if !receiver_class.is_empty() {
        if let Some(uuid) = [receiver_class, &capitalized]
            .into_iter()
            .find_map(|class| lookup_local_fqn(class, &intent.method, caller_file_path, ctx))
        {
            return Some(disambiguate_overload(uuid, intent, ctx));
        }

        let needles = [
            format!("{}.{}", receiver_class, intent.method),
            format!("{}.{}", capitalized, intent.method),
            format!("{}::{}", receiver_class, intent.method),
            format!("{}::{}", capitalized, intent.method),
        ];
        // The predicate is deliberately loose about the module path
        // (`pkg.alpha.Widget.render` and `pkg.beta.Widget.render` both match
        // `Widget.render`), so several FQNs hit at once when a method name is
        // reused across module paths. Collect every hit and rank them instead
        // of returning the first one found, their order being randomized per
        // process. It is strict about segment
        // boundaries, though: `LookupService.listOptions` must never match
        // `DefaultLookupService.listOptions` (issue #29).
        let candidates: Vec<(&str, Uuid)> = ctx
            .fqn_segments
            .sharing_last_segment(&intent.method)
            .filter(|(fqn, uuid)| {
                needles
                    .iter()
                    .any(|needle| contains_on_segment_boundary(fqn, needle))
                    && !shadowed(uuid)
            })
            .filter_map(|(fqn, uuid)| {
                Some((fqn, first_callable(fqn, &uuid, caller_file_path, ctx)?))
            })
            .collect();
        if let Some(uuid) =
            pick_deterministic_candidate(&candidates, Some((caller_file_path, ctx.uuid_to_file)))
        {
            return Some(disambiguate_overload(uuid, intent, ctx));
        }
    }

    if let Some(uuids) = ctx.name_to_uuids.get(&intent.method)
        && let Some(u) = resolve_homonym_fallback(
            uuids,
            intent.arg_count,
            Some(receiver.as_str()),
            caller_file_path,
            ctx,
        )
    {
        return Some(u);
    }

    None
}

/// Whether a JavaScript/TypeScript receiverless call may target `uuid`.
/// Cross-file targets require an import binding, and fields/constants are
/// never callable targets. Same-file import aliases stay eligible so the
/// alias pass can redirect them to their imported function (issue #48).
/// The kind of a target outside the batch (an unchanged file in an
/// incremental run) is read from the graph, so the same targets are kept as
/// in a `--clean` run (issue #96); one of unknown kind is kept on its import
/// binding.
fn javascript_bare_call_candidate(
    uuid: &Uuid,
    caller_file_path: &str,
    imported: bool,
    ctx: &ResolutionContext,
) -> bool {
    let same_file = ctx
        .uuid_to_file
        .get(uuid)
        .is_some_and(|file| file == caller_file_path);
    if !same_file && !imported {
        return false;
    }
    let callable = ctx
        .uuid_to_kind
        .and_then(|kinds| kinds.get(uuid))
        .is_none_or(|kind| {
            matches!(
                kind,
                EntityKind::Function | EntityKind::Method | EntityKind::Class
            )
        });
    callable || (same_file && ctx.alias_map.contains_key(uuid))
}

/// The `candidates` of a JavaScript/TypeScript bare call to `name` that the
/// modules `caller_file` imports `name` from may declare (issue #140):
/// those of the module file a relative specifier names, else, when it
/// declares none, those under the directory of that name, which the module
/// may re-export (`./lib` → `lib/index.js` → `lib/impl.js`). The caller's
/// own declarations stay, so a renamed import's alias keeps its redirect.
/// With no relative specifier (a package, a path alias) the candidates are
/// left as they are; a module outside the repository declares none of them.
fn within_imported_modules(
    candidates: Vec<Uuid>,
    name: &str,
    caller_file: &str,
    scope: &ImportScope,
    ctx: &ResolutionContext,
) -> Vec<Uuid> {
    let specifiers: Vec<&str> = scope
        .module_sources_of(name)
        .filter(|specifier| module_paths::is_relative_specifier(specifier))
        .collect();
    if specifiers.is_empty() {
        return candidates;
    }
    let modules: Vec<String> = specifiers
        .iter()
        .filter_map(|specifier| module_paths::relative_module_path(caller_file, specifier))
        .collect();
    // `None`: the caller's own file; `Some(match)`: a file of a module.
    let placement = |uuid: &Uuid| -> Option<Option<module_paths::ModuleMatch>> {
        let file = ctx.uuid_to_file.get(uuid)?;
        if file == caller_file {
            return Some(None);
        }
        modules
            .iter()
            .filter_map(|module| module_paths::module_match(module, file))
            .min()
            .map(Some)
    };
    let best = candidates.iter().filter_map(|uuid| placement(uuid)?).min();
    candidates
        .into_iter()
        .filter(|uuid| placement(uuid).is_some_and(|p| p.is_none() || p == best))
        .collect()
}

/// What the module a file imports `local_name` from exports by default
/// (`import Power from './engine'`, issue #230). None for a package, and for
/// a module whose default export is unknown (`export default wrap(Engine)`).
fn default_import_target(
    local_name: &str,
    file_path: &str,
    scope: &ImportScope,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    scope
        .module_sources_of(local_name)
        .flat_map(|specifier| module_paths::relative_module_files(file_path, specifier))
        .find_map(|file| ctx.default_exports.get(&file).copied())
        .flatten()
}

/// A bare call to a name a JavaScript/TypeScript import renames
/// (`import { helper as h }`, `const { helper: h } = require(…)`) calls what
/// the module declares under the original name (issue #149), or exports by
/// default. The caller's own declarations of that name are another binding.
fn resolve_renamed_import_call(
    intent: &CallIntent,
    caller_file_path: &str,
    scope: &ImportScope,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let exported = scope.imported_name_of(&intent.method)?;
    if exported == DEFAULT_EXPORT {
        return default_import_target(&intent.method, caller_file_path, scope, ctx);
    }
    let candidates: Vec<Uuid> = ctx
        .name_to_uuids
        .get(exported)?
        .iter()
        .copied()
        .filter(|uuid| {
            ctx.uuid_to_file
                .get(uuid)
                .is_some_and(|file| file != caller_file_path)
                && javascript_bare_call_candidate(uuid, caller_file_path, true, ctx)
        })
        .collect();
    let candidates =
        within_imported_modules(candidates, &intent.method, caller_file_path, scope, ctx);
    resolve_homonym_fallback(&candidates, intent.arg_count, None, caller_file_path, ctx)
}

fn resolve_bare_call(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    if intent.receiver.is_some() {
        return None;
    }
    let caller_file_path = caller.file_path;
    if caller.is_javascript
        && let Some(scope) = ctx.import_scopes.get(caller_file_path)
        && let Some(uuid) = resolve_renamed_import_call(intent, caller_file_path, scope, ctx)
    {
        return Some(uuid);
    }
    let uuids = ctx.name_to_uuids.get(&intent.method)?;
    if caller.is_javascript {
        let scope = ctx.import_scopes.get(caller_file_path);
        let imported = scope.is_some_and(|scope| {
            scope
                .module_bindings
                .iter()
                .any(|binding| binding == &intent.method)
        });
        let candidates: Vec<Uuid> = uuids
            .iter()
            .copied()
            .filter(|uuid| javascript_bare_call_candidate(uuid, caller_file_path, imported, ctx))
            .collect();
        let candidates = match scope {
            Some(scope) => {
                within_imported_modules(candidates, &intent.method, caller_file_path, scope, ctx)
            }
            None => candidates,
        };
        return resolve_homonym_fallback(
            &candidates,
            intent.arg_count,
            None,
            caller_file_path,
            ctx,
        );
    }
    if caller_file_path.ends_with(".rs") {
        // `m()` is a function, never a method.
        let functions: Vec<Uuid> = uuids
            .iter()
            .copied()
            .filter(|uuid| !is_rust_method(uuid, ctx))
            .collect();
        return resolve_homonym_fallback(&functions, None, None, caller_file_path, ctx);
    }
    resolve_homonym_fallback(uuids, intent.arg_count, None, caller_file_path, ctx)
}

pub(crate) fn resolve_single_call_intent(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext,
) -> Option<Uuid> {
    let caller_file_path = caller.file_path;
    // `super.` calls are terminal: an unresolved super() must never fall
    // through to the bare-name fallback (it would be misattributed to self).
    if intent.receiver.as_deref().is_some_and(is_super_receiver) {
        return resolve_super_call(intent, caller, ctx);
    }
    if let Some(module_path) = intent
        .receiver
        .as_deref()
        .filter(|receiver| receiver.ends_with(MODULE_PATH_END) && caller.file_path.ends_with(".rs"))
    {
        return resolve_rust_module_path_call(intent, module_path, caller, ctx);
    }
    if caller.is_rust
        && let Some(receiver) = intent.receiver.as_deref()
        && is_rust_compound_receiver(receiver)
    {
        return resolve_rust_compound_receiver_call(intent, receiver, caller, ctx);
    }
    resolve_implicit_this_call(intent, caller, ctx)
        .or_else(|| resolve_static_receiver_call(intent, caller, ctx))
        .or_else(|| resolve_snake_case_receiver_call(intent, caller, ctx))
        .or_else(|| resolve_receiver_call(intent, caller_file_path, ctx))
        .or_else(|| resolve_bare_call(intent, caller, ctx))
}

#[cfg(test)]
mod tests {
    use super::super::test_utils::*;
    use super::*;
    use crate::models::{
        EntityKind, ImportScope, ReferenceIntent, RelationshipType, ResolutionEntity,
    };
    use crate::pipeline::ingest::resolve::resolve_reference_intents;

    #[test]
    fn test_resolve_local_call() {
        let mut caller = mock_resolution_entity("methodA", "ClassA.methodA", Some("ClassA"));
        let callee = mock_resolution_entity("methodB", "ClassA.methodB", Some("ClassA"));

        caller.reference_intents.push(ReferenceIntent::Call {
            method: "methodB".to_string(),
            receiver: None,
            line: 10,
            arg_count: None,
        });

        let mut entities = vec![caller, callee];
        resolve_reference_intents(&mut entities);

        assert_eq!(entities[0].relationships.len(), 1);
        assert_eq!(
            entities[0].relationships[0],
            (entities[1].uuid, RelationshipType::Calls)
        );
    }

    /// Issue #48: JavaScript modules do not see declarations from unrelated
    /// files, and a receiverless call can never target a class field.
    #[test]
    fn test_js_bare_call_does_not_bind_cross_file_field() {
        let mut caller = mock_resolution_entity_with_kind(
            "update",
            "CartStore.update",
            Some("CartStore"),
            "orders.ts",
            EntityKind::Method,
        );
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "snapshot".to_string(),
            receiver: None,
            line: 6,
            arg_count: None,
        });
        let field = mock_resolution_entity_with_kind(
            "snapshot",
            "ProductCardComponent.snapshot",
            Some("ProductCardComponent"),
            "catalog.ts",
            EntityKind::Constant,
        );

        let mut entities = vec![caller, field];
        resolve_reference_intents(&mut entities);
        assert!(entities[0].relationships.is_empty());
    }

    /// A cross-file JavaScript function requires an import binding; a
    /// same-file function remains visible without one.
    #[test]
    fn test_js_bare_call_uses_module_scope() {
        let imported = mock_resolution_entity_with_kind(
            "applyDiscount",
            "applyDiscount",
            None,
            "discount.ts",
            EntityKind::Function,
        );
        let local = mock_resolution_entity_with_kind(
            "formatTotal",
            "formatTotal",
            None,
            "orders.ts",
            EntityKind::Function,
        );
        let mut caller = mock_resolution_entity_with_kind(
            "update",
            "update",
            None,
            "orders.ts",
            EntityKind::Function,
        );
        caller.reference_intents = vec![
            ReferenceIntent::Call {
                method: "applyDiscount".to_string(),
                receiver: None,
                line: 6,
                arg_count: Some(2),
            },
            ReferenceIntent::Call {
                method: "formatTotal".to_string(),
                receiver: None,
                line: 7,
                arg_count: Some(1),
            },
        ];
        let imported_uuid = imported.uuid;
        let local_uuid = local.uuid;

        let mut entities = vec![caller, imported, local];
        resolve_reference_intents(&mut entities);
        assert_eq!(
            entities[0].relationships,
            vec![(local_uuid, RelationshipType::Calls)]
        );

        entities[0].import_scope = Some(std::sync::Arc::new(ImportScope {
            module_bindings: vec!["applyDiscount".to_string()],
            ..ImportScope::default()
        }));
        resolve_reference_intents(&mut entities);
        assert!(
            entities[0]
                .relationships
                .contains(&(imported_uuid, RelationshipType::Calls))
        );
    }

    /// An imported target of unknown kind (none in the mappings) is kept on
    /// its import binding; only a known field/constant is rejected.
    #[test]
    fn test_js_bare_call_binds_imported_target_outside_the_batch() {
        let mut caller = mock_resolution_entity_with_kind(
            "update",
            "update",
            None,
            "orders.ts",
            EntityKind::Function,
        );
        caller.import_scope = Some(std::sync::Arc::new(ImportScope {
            module_bindings: vec!["applyDiscount".to_string()],
            ..ImportScope::default()
        }));
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "applyDiscount".to_string(),
            receiver: None,
            line: 1,
            arg_count: None,
        });
        let unchanged = Uuid::new_v4();
        let mut entities = vec![caller];
        crate::pipeline::ingest::resolve::resolve_reference_intents_with_context(
            &mut entities,
            HashMap::from([("applyDiscount".to_string(), unchanged)]),
            HashMap::from([("applyDiscount".to_string(), vec![unchanged])]),
        );
        assert_eq!(
            entities[0].relationships,
            vec![(unchanged, RelationshipType::Calls)]
        );
    }

    /// Issue #49: a `this.x` access to a field is a reference; to a getter
    /// (a method) it is a call.
    #[test]
    fn test_member_access_edge_depends_on_target_kind() {
        let field = mock_resolution_entity_with_kind(
            "items",
            "CartStore.items",
            Some("CartStore"),
            "cart.ts",
            EntityKind::Constant,
        );
        let getter = mock_resolution_entity_with_kind(
            "total",
            "CartStore.total",
            Some("CartStore"),
            "cart.ts",
            EntityKind::Method,
        );
        let mut caller = mock_resolution_entity_with_kind(
            "reset",
            "CartStore.reset",
            Some("CartStore"),
            "cart.ts",
            EntityKind::Method,
        );
        caller.reference_intents = ["items", "total"]
            .into_iter()
            .map(|member| ReferenceIntent::MemberAccess {
                member: member.to_string(),
                receiver: "this".to_string(),
                line: 1,
            })
            .collect();
        let (field_uuid, getter_uuid) = (field.uuid, getter.uuid);

        let mut entities = vec![field, getter, caller];
        resolve_reference_intents(&mut entities);
        assert_eq!(
            entities[2].relationships,
            vec![
                (field_uuid, RelationshipType::References),
                (getter_uuid, RelationshipType::Calls),
            ]
        );
    }

    /// Mappings holding the entities `(name, fqn, kind)` read from the
    /// graph, outside the batch.
    fn stored_mappings(
        stored: &[(&str, &str, EntityKind)],
    ) -> (crate::db::graph::EntityMappings, Vec<Uuid>) {
        let mut mappings = crate::db::graph::EntityMappings::default();
        let uuids = stored
            .iter()
            .map(|(name, fqn, kind)| {
                let uuid = Uuid::new_v4();
                mappings.fqn_to_uuid.insert(fqn.to_string(), uuid);
                mappings
                    .name_to_uuids
                    .entry(name.to_string())
                    .or_default()
                    .push(uuid);
                mappings.target_kinds.insert(uuid, kind.clone());
                uuid
            })
            .collect();
        (mappings, uuids)
    }

    /// Issue #96: `app.use(this.handler)` re-indexed alone, the inherited
    /// method read from the graph, is a call, as in a `--clean` run.
    #[test]
    fn test_member_access_to_a_method_outside_the_batch_is_a_call() {
        let mut app =
            mock_resolution_entity_with_kind("App", "App", None, "src/App.ts", EntityKind::Class);
        app.reference_intents.push(ReferenceIntent::Extends {
            parent: "Base".to_string(),
            line: 3,
        });
        let mut register =
            mock_resolution_entity_at("register", "App.register", Some("App"), "src/App.ts");
        register.reference_intents = vec![ReferenceIntent::MemberAccess {
            member: "handler".to_string(),
            receiver: "this".to_string(),
            line: 5,
        }];
        let (mappings, uuids) = stored_mappings(&[
            ("Base", "Base", EntityKind::Class),
            ("handler", "Base.handler", EntityKind::Method),
        ]);

        let mut entities = vec![register, app];
        crate::pipeline::ingest::resolve::resolve_reference_intents_with_mappings(
            &mut entities,
            mappings,
        );

        assert_eq!(
            entities[0].relationships,
            vec![(uuids[1], RelationshipType::Calls)]
        );
    }

    /// Issue #96: a bare call to imported names read from the graph binds
    /// as in a `--clean` run: never to a constant, to the function of a
    /// name declared both ways.
    #[test]
    fn test_js_bare_call_skips_constants_outside_the_batch() {
        let mut run = mock_resolution_entity_with_kind(
            "run",
            "run",
            None,
            "src/app.ts",
            EntityKind::Function,
        );
        run.import_scope = Some(std::sync::Arc::new(ImportScope {
            module_bindings: vec!["debounced".to_string(), "arrow".to_string()],
            ..ImportScope::default()
        }));
        run.reference_intents = ["debounced", "arrow"]
            .into_iter()
            .map(|method| ReferenceIntent::Call {
                method: method.to_string(),
                receiver: None,
                line: 4,
                arg_count: None,
            })
            .collect();
        let (mappings, uuids) = stored_mappings(&[
            ("debounced", "debounced", EntityKind::Constant),
            ("arrow", "arrow", EntityKind::Constant),
            ("arrow", "arrow", EntityKind::Function),
        ]);

        let mut entities = vec![run];
        crate::pipeline::ingest::resolve::resolve_reference_intents_with_mappings(
            &mut entities,
            mappings,
        );

        assert_eq!(
            entities[0].relationships,
            vec![(uuids[2], RelationshipType::Calls)]
        );
    }

    #[test]
    fn test_resolve_static_call() {
        let mut caller = mock_resolution_entity("main", "App.main", None);
        let callee = mock_resolution_entity("staticMethod", "Utils.staticMethod", Some("Utils"));

        caller.reference_intents.push(ReferenceIntent::Call {
            method: "staticMethod".to_string(),
            receiver: Some("Utils".to_string()),
            line: 5,
            arg_count: None,
        });

        let mut entities = vec![caller, callee];
        resolve_reference_intents(&mut entities);

        assert_eq!(entities[0].relationships.len(), 1);
        assert_eq!(
            entities[0].relationships[0],
            (entities[1].uuid, RelationshipType::Calls)
        );
    }

    #[test]
    fn test_resolve_instance_call_fuzzy() {
        let mut caller = mock_resolution_entity("doWork", "Service.doWork", Some("Service"));
        let callee = mock_resolution_entity("execute", "Worker.execute", Some("Worker"));

        caller.reference_intents.push(ReferenceIntent::Call {
            method: "execute".to_string(),
            receiver: Some("worker".to_string()),
            line: 20,
            arg_count: None,
        });

        let mut entities = vec![caller, callee];
        resolve_reference_intents(&mut entities);

        assert_eq!(entities[0].relationships.len(), 1);
        assert_eq!(
            entities[0].relationships[0],
            (entities[1].uuid, RelationshipType::Calls)
        );
    }

    #[test]
    fn test_e2e_rust_same_file_function_resolution() {
        let function = |name: &str, module: &str, file_path: &str| {
            let fqn = format!("knot::pipeline::parser::{module}::{name}");
            mock_resolution_entity_with_kind(name, &fqn, None, file_path, EntityKind::Function)
        };
        let calling = |line: usize, caller: ResolutionEntity| ResolutionEntity {
            reference_intents: vec![ReferenceIntent::Call {
                method: "find_nearest_entity_by_line".to_string(),
                receiver: None,
                line,
                arg_count: None,
            }],
            ..caller
        };
        let orphans_file = "src/pipeline/parser/orphans.rs";
        let rust_file = "src/pipeline/parser/languages/rust.rs";

        let orphans_fn = function("find_nearest_entity_by_line", "orphans", orphans_file);
        let rust_fn = function("find_nearest_entity_by_line", "languages::rust", rust_file);
        let rust_caller = calling(
            258,
            function("collect_rust_type_references", "languages::rust", rust_file),
        );
        let orphans_caller = calling(
            8,
            function("collect_orphaned_references", "orphans", orphans_file),
        );

        let orphans_fn_uuid = orphans_fn.uuid;
        let rust_fn_uuid = rust_fn.uuid;

        let mut entities = vec![orphans_fn, rust_fn, rust_caller, orphans_caller];
        resolve_reference_intents(&mut entities);

        let rust_caller_rels = &entities[2].relationships;
        assert_eq!(rust_caller_rels.len(), 1);
        assert_eq!(rust_caller_rels[0], (rust_fn_uuid, RelationshipType::Calls));

        let orphans_caller_rels = &entities[3].relationships;
        assert_eq!(orphans_caller_rels.len(), 1);
        assert_eq!(
            orphans_caller_rels[0],
            (orphans_fn_uuid, RelationshipType::Calls)
        );
    }

    #[test]
    fn test_resolve_self_method_same_class_name_collision() {
        let module_func = mock_resolution_entity_with_kind(
            "do_thing",
            "do_thing",
            None,
            "lora.py",
            EntityKind::Function,
        );
        let my_class = mock_resolution_entity_with_kind(
            "MyLoader",
            "MyLoader",
            None,
            "nodes.py",
            EntityKind::Class,
        );
        let class_method = mock_resolution_entity_with_kind(
            "do_thing",
            "MyLoader.do_thing",
            Some("MyLoader"),
            "nodes.py",
            EntityKind::Method,
        );

        let mut caller_method = mock_resolution_entity_with_kind(
            "caller",
            "MyLoader.caller",
            Some("MyLoader"),
            "nodes.py",
            EntityKind::Method,
        );
        caller_method.reference_intents = vec![ReferenceIntent::Call {
            method: "do_thing".to_string(),
            receiver: Some("self".to_string()),
            line: 20,
            arg_count: None,
        }];

        let module_uuid = module_func.uuid;
        let class_method_uuid = class_method.uuid;

        let mut entities = vec![module_func, my_class, class_method, caller_method];
        resolve_reference_intents(&mut entities);

        let caller = entities.iter().find(|e| e.name == "caller").unwrap();
        assert!(
            caller
                .relationships
                .contains(&(class_method_uuid, RelationshipType::Calls))
        );
        assert!(
            !caller
                .relationships
                .contains(&(module_uuid, RelationshipType::Calls))
        );
    }

    #[test]
    fn test_resolve_rust_qualified_call_with_homonyms() {
        let widget_a_new =
            mock_resolution_entity_at("new", "WidgetA::new", Some("WidgetA"), "test/sample.rs");
        let widget_b_new =
            mock_resolution_entity_at("new", "WidgetB::new", Some("WidgetB"), "test/sample.rs");

        let mut caller = mock_resolution_entity_with_kind(
            "exercise_qualified_calls",
            "exercise_qualified_calls",
            None,
            "test/sample.rs",
            EntityKind::Function,
        );
        caller.reference_intents = vec![ReferenceIntent::Call {
            method: "new".to_string(),
            receiver: Some("WidgetA".to_string()),
            line: 50,
            arg_count: None,
        }];

        let widget_a_new_uuid = widget_a_new.uuid;
        let widget_b_new_uuid = widget_b_new.uuid;

        let mut entities = vec![widget_a_new, widget_b_new, caller];
        resolve_reference_intents(&mut entities);

        let caller_entity = entities.last().unwrap();
        assert!(
            caller_entity
                .relationships
                .contains(&(widget_a_new_uuid, RelationshipType::Calls))
        );
        assert!(
            !caller_entity
                .relationships
                .contains(&(widget_b_new_uuid, RelationshipType::Calls))
        );
    }

    #[test]
    fn test_resolve_rust_self_method_call() {
        let foo_helper =
            mock_resolution_entity_at("helper", "Foo::helper", Some("Foo"), "test/sample.rs");

        let mut foo_bar =
            mock_resolution_entity_at("bar", "Foo::bar", Some("Foo"), "test/sample.rs");
        foo_bar.reference_intents = vec![ReferenceIntent::Call {
            method: "helper".to_string(),
            receiver: Some("Foo".to_string()),
            line: 30,
            arg_count: None,
        }];

        let foo_helper_uuid = foo_helper.uuid;

        let mut entities = vec![foo_helper, foo_bar];
        resolve_reference_intents(&mut entities);

        let foo_bar_entity = entities.last().unwrap();
        assert!(
            foo_bar_entity
                .relationships
                .contains(&(foo_helper_uuid, RelationshipType::Calls))
        );
    }

    /// Issue #200: a function with internal linkage is called from its own
    /// file and from those compiled with it, whatever other file calls a
    /// function of its name.
    #[test]
    fn test_internal_function_is_called_from_its_translation_unit() {
        use crate::pipeline::ingest::resolve::resolve_reference_intents_with_mappings;

        let function = |name: &str, file: &str| {
            mock_resolution_entity_with_kind(name, name, None, file, EntityKind::CFunction)
        };
        // The file the call of `caller` binds to, `includes` being the source
        // files each file includes.
        let target = |caller: &str, defined: &[&str], includes: Option<(&str, &[&str])>| {
            let mut entities = vec![ResolutionEntity {
                reference_intents: vec![ReferenceIntent::Call {
                    method: "scale".to_string(),
                    receiver: None,
                    line: 1,
                    arg_count: Some(1),
                }],
                ..function("run", caller)
            }];
            entities.extend(defined.iter().map(|definition| {
                let file = definition.trim_start_matches("static ");
                ResolutionEntity {
                    internal_linkage: file != *definition,
                    ..function("scale", file)
                }
            }));
            entities.extend(includes.map(|(file, sources)| ResolutionEntity {
                included_sources: sources.iter().map(|source| source.to_string()).collect(),
                ..function("<module>", file)
            }));
            let files: HashMap<Uuid, String> = entities
                .iter()
                .map(|e| (e.uuid, e.file_path.clone()))
                .collect();
            resolve_reference_intents(&mut entities);
            entities[0]
                .relationships
                .first()
                .map(|(uuid, _)| files[uuid].clone())
        };
        for (caller, defined, includes, expected) in [
            ("b.c", &["static a.c"][..], None, None),
            ("a.c", &["static a.c"], None, Some("a.c")),
            ("b.c", &["static a.c", "static b.c"], None, Some("b.c")),
            ("b.c", &["static a.c", "static c.c"], None, None),
            // The one other files can call, whatever file comes first.
            ("b.c", &["static a.c", "z.c"], None, Some("z.c")),
            ("b.c", &["include/util.h"], None, Some("include/util.h")),
            // One of the files includes the other, or a third one both.
            (
                "test/b.c",
                &["static src/a.c"],
                Some(("test/b.c", &["a.c"][..])),
                Some("src/a.c"),
            ),
            (
                "part.c",
                &["static a.c"],
                Some(("a.c", &["part.c"])),
                Some("a.c"),
            ),
            (
                "rt.c",
                &["static dl.c"],
                Some(("all.c", &["rt.c", "dl.c"])),
                Some("dl.c"),
            ),
            ("rt.c", &["static dl.c"], Some(("all.c", &["rt.c"])), None),
        ] {
            assert_eq!(
                target(caller, defined, includes).as_deref(),
                expected,
                "{caller} calls {defined:?}"
            );
        }

        // One of a dependency, or read from the graph.
        for (caller, stored_file, expected) in [
            ("b.c", Some("a.c"), 0),
            ("a.c", Some("a.c"), 1),
            ("a.c", None, 0),
        ] {
            let (mut mappings, uuids) =
                stored_mappings(&[("scale", "scale", EntityKind::CFunction)]);
            mappings.internal_functions.insert(uuids[0]);
            if let Some(file) = stored_file {
                let stored = crate::db::graph::StoredEntity {
                    name: "scale".to_string(),
                    fqn: "scale".to_string(),
                    file_path: file.to_string(),
                    ..Default::default()
                };
                mappings.local_entities.insert(uuids[0], stored);
            }
            let mut entities = vec![ResolutionEntity {
                reference_intents: vec![ReferenceIntent::Call {
                    method: "scale".to_string(),
                    receiver: None,
                    line: 1,
                    arg_count: Some(1),
                }],
                ..function("run", caller)
            }];
            resolve_reference_intents_with_mappings(&mut entities, mappings);
            assert_eq!(entities[0].relationships.len(), expected, "{caller}");
        }
    }

    /// A crate-anchored Rust method (`<crate>::<module>::<Type>::<method>`)
    /// as the Rust qualifier emits it, with its `enclosing_class_fqn`.
    fn rust_method(name: &str, type_fqn: &str, file_path: &str) -> ResolutionEntity {
        let type_name = type_fqn.rsplit("::").next().unwrap();
        let mut entity = mock_resolution_entity_with_kind(
            name,
            &format!("{type_fqn}::{name}"),
            Some(type_name),
            file_path,
            EntityKind::RustMethod,
        );
        entity.enclosing_class_fqn = Some(type_fqn.to_string());
        entity
    }

    fn self_call(method: &str) -> ReferenceIntent {
        ReferenceIntent::Call {
            method: method.to_string(),
            receiver: Some("self".to_string()),
            line: 1,
            arg_count: None,
        }
    }

    /// Issue #36: `self.helper()` must bind to the enclosing type's method
    /// through its crate-anchored FQN, never to a homonym on another type in
    /// the same file nor to the same-named type in another module.
    #[test]
    fn test_resolve_rust_self_call_with_crate_anchored_fqns() {
        let own = rust_method("compute_value", "shop::PriceAdjuster", "src/lib.rs");
        let same_file_homonym =
            rust_method("compute_value", "shop::DiscountAdjuster", "src/lib.rs");
        let other_module = rust_method(
            "compute_value",
            "shop::other::PriceAdjuster",
            "src/other.rs",
        );
        let mut caller = rust_method("adjust", "shop::PriceAdjuster", "src/lib.rs");
        caller.reference_intents = vec![self_call("compute_value")];
        let mut other_caller =
            rust_method("recompute", "shop::other::PriceAdjuster", "src/other.rs");
        other_caller.reference_intents = vec![self_call("compute_value")];

        let own_uuid = own.uuid;
        let other_module_uuid = other_module.uuid;

        let mut entities = vec![same_file_homonym, other_module, own, caller, other_caller];
        resolve_reference_intents(&mut entities);

        assert_eq!(
            entities[3].relationships,
            vec![(own_uuid, RelationshipType::Calls)]
        );
        assert_eq!(
            entities[4].relationships,
            vec![(other_module_uuid, RelationshipType::Calls)]
        );
    }

    /// Without `enclosing_class_fqn` (e.g. fixtures with no crate root), a
    /// `self` call still resolves through the short type name.
    #[test]
    fn test_resolve_rust_self_call_without_enclosing_fqn() {
        let own = rust_method("helper", "__loose::sample::Foo", "sample.rs");
        let homonym = rust_method("helper", "__loose::sample::Bar", "sample.rs");
        let mut caller = rust_method("run", "__loose::sample::Foo", "sample.rs");
        caller.enclosing_class_fqn = None;
        caller.reference_intents = vec![self_call("helper")];

        let own_uuid = own.uuid;
        let mut entities = vec![homonym, own, caller];
        resolve_reference_intents(&mut entities);

        assert_eq!(
            entities[2].relationships,
            vec![(own_uuid, RelationshipType::Calls)]
        );
    }

    fn receiver_call(method: &str, receiver: &str) -> ReferenceIntent {
        ReferenceIntent::Call {
            method: method.to_string(),
            receiver: Some(receiver.to_string()),
            line: 1,
            arg_count: None,
        }
    }

    /// Resolve `intents` issued by a Rust method of `shop::PriceAdjuster`
    /// against `targets` and return the FQNs it ends up calling.
    fn rust_call_targets(
        targets: Vec<ResolutionEntity>,
        intents: Vec<ReferenceIntent>,
    ) -> Vec<String> {
        let mut caller = rust_method("caller", "shop::PriceAdjuster", "src/lib.rs");
        caller.reference_intents = intents;
        let mut entities = targets;
        entities.push(caller);
        resolve_reference_intents(&mut entities);

        let caller = entities.last().unwrap();
        let mut fqns: Vec<String> = caller
            .relationships
            .iter()
            .filter_map(|(uuid, _)| entities.iter().find(|e| e.uuid == *uuid))
            .map(|e| e.fqn.clone())
            .collect();
        fqns.sort();
        fqns
    }

    /// Issue #36: a std method on a receiver of unknown type
    /// (`skus.iter().collect()`, `self.label.as_str()`) must never bind to
    /// the only user-defined method that happens to share its name.
    #[test]
    fn test_resolve_rust_compound_receiver_skips_name_only_fallback() {
        let targets = vec![
            rust_method("collect", "shop::recall::Pool", "src/recall.rs"),
            rust_method("as_str", "shop::query::Tier", "src/query.rs"),
            mock_resolution_entity_at(
                "find",
                "AlphaSearchService.find",
                Some("AlphaSearchService"),
                "web/alpha.ts",
            ),
        ];
        let intents = vec![
            receiver_call("collect", "skus.iter().map()"),
            receiver_call("as_str", "self.label"),
            receiver_call("find", "self.items.iter()"),
        ];
        assert!(rust_call_targets(targets, intents).is_empty());
    }

    /// `self.m()` with no `m` on the enclosing type (e.g. a derived
    /// `self.clone()`) is terminal: no fallback to a same-named method.
    #[test]
    fn test_resolve_rust_self_call_is_terminal() {
        let targets = vec![rust_method("clone", "shop::Other", "src/lib.rs")];
        let intents = vec![self_call("clone")];
        assert!(rust_call_targets(targets, intents).is_empty());
    }

    /// The last path segment of a compound receiver is evidence of its type:
    /// `self.repo.save()` → `Repo::save`, `self.price_rules().apply()` →
    /// `PriceRules::apply` (snake_case getter/field named after its type).
    #[test]
    fn test_resolve_rust_compound_receiver_by_last_segment_type() {
        let targets = vec![
            rust_method("save", "shop::store::Repo", "src/store.rs"),
            rust_method("save", "shop::Draft", "src/lib.rs"),
            rust_method("apply", "shop::rules::PriceRules", "src/rules.rs"),
        ];
        let intents = vec![
            receiver_call("save", "self.repo"),
            receiver_call("apply", "self.price_rules()"),
        ];
        assert_eq!(
            rust_call_targets(targets, intents),
            vec!["shop::rules::PriceRules::apply", "shop::store::Repo::save"]
        );
    }

    /// A plain identifier receiver keeps the pre-existing resolution ladder
    /// (including the name-only fallback) — only compound receivers, which
    /// the Rust parser used to drop entirely, are evidence-only.
    #[test]
    fn test_resolve_rust_identifier_receiver_unchanged() {
        let targets = vec![rust_method(
            "adjust",
            "shop::pricing::PriceAdjuster",
            "src/pricing.rs",
        )];
        let intents = vec![receiver_call("adjust", "adjuster")];
        assert_eq!(
            rust_call_targets(targets, intents),
            vec!["shop::pricing::PriceAdjuster::adjust"]
        );
    }

    #[test]
    fn test_resolve_fallback_uniqueness_guard() {
        let mut caller = mock_resolution_entity("main", "App.main", None);
        let callee1 =
            mock_resolution_entity_at("new", "Class1.new", Some("Class1"), "test/file1.java");
        let callee2 =
            mock_resolution_entity_at("new", "Class2.new", Some("Class2"), "test/file2.java");

        caller.reference_intents.push(ReferenceIntent::Call {
            method: "new".to_string(),
            receiver: None,
            line: 10,
            arg_count: None,
        });

        let mut entities = vec![caller, callee1, callee2];
        resolve_reference_intents(&mut entities);

        assert_eq!(entities[0].relationships.len(), 0);
    }

    /// Arity is a filter, not evidence (issue #35): two `add` homonyms in
    /// other files, one of them with the call's arity, are still ambiguous.
    /// The repository-wide "unique by arity" pick bound every `x.isEmpty(y)`
    /// to the only one-parameter `isEmpty` of an unrelated class.
    #[test]
    fn test_resolve_fallback_arg_count_alone_is_not_evidence() {
        let mut caller = mock_resolution_entity("main", "App.main", None);
        let mut callee1 =
            mock_resolution_entity_at("add", "Calc.add", Some("Calc"), "test/calc.java");
        callee1.signature = Some("add(int, int)".to_string()); // 2 args

        let mut callee2 =
            mock_resolution_entity_at("add", "List.add", Some("List"), "test/list.java");
        callee2.signature = Some("add(int)".to_string()); // 1 arg

        caller.reference_intents.push(ReferenceIntent::Call {
            method: "add".to_string(),
            receiver: None,
            line: 10,
            arg_count: Some(2),
        });

        let mut entities = vec![caller, callee1, callee2];
        resolve_reference_intents(&mut entities);

        assert!(entities[0].relationships.is_empty());
    }

    /// A same-file homonym is only bound when its arity does not contradict
    /// the call, so a test method `chat()` calling `api().chat(request)` no
    /// longer gets a false self-recursion edge.
    #[test]
    fn test_resolve_fallback_same_file_respects_arity() {
        let mut caller =
            mock_resolution_entity_at("chat", "ApiIT.chat", Some("ApiIT"), "test/ApiIT.java");
        caller.signature = Some("()".to_string());
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "chat".to_string(),
            receiver: None,
            line: 10,
            arg_count: Some(1),
        });
        let mut helper =
            mock_resolution_entity_at("chat", "ApiIT.chat", Some("ApiIT"), "test/ApiIT.java");
        helper.signature = Some("(String prompt)".to_string());
        let mut other = mock_resolution_entity_at("chat", "Api.chat", Some("Api"), "test/Api.java");
        other.signature = Some("(Request request)".to_string());

        let helper_uuid = helper.uuid;
        let mut entities = vec![caller, helper, other];
        resolve_reference_intents(&mut entities);

        assert_eq!(
            entities[0].relationships,
            vec![(helper_uuid, RelationshipType::Calls)]
        );
    }

    /// Resolve the local `batch` against itself plus the dependency
    /// entities `(fqn, name)`, loaded from the graph as in a cross-repo run;
    /// `local_types` are local type names loaded from the graph (declared in
    /// files outside the batch). Returns the FQNs `batch[caller]` calls,
    /// dependency targets prefixed with `dep:`.
    fn cross_repo_targets(
        mut batch: Vec<ResolutionEntity>,
        caller: usize,
        dependencies: &[(&str, &str)],
        local_types: &[&str],
    ) -> Vec<String> {
        let mut mappings = crate::db::graph::EntityMappings::default();
        let mut dep_fqns: HashMap<Uuid, String> = HashMap::new();
        for (fqn, name) in dependencies {
            let uuid = Uuid::new_v4();
            mappings.fqn_to_uuid.insert(fqn.to_string(), uuid);
            mappings
                .name_to_uuids
                .entry(name.to_string())
                .or_default()
                .push(uuid);
            mappings.dependency_uuids.insert(uuid);
            dep_fqns.insert(uuid, format!("dep:{fqn}"));
        }
        mappings
            .local_type_names
            .extend(local_types.iter().map(|t| t.to_string()));
        crate::pipeline::ingest::resolve::resolve_reference_intents_with_mappings(
            &mut batch, mappings,
        );
        let mut targets: Vec<String> = batch[caller]
            .relationships
            .iter()
            .filter_map(|(uuid, _)| {
                dep_fqns.get(uuid).cloned().or_else(|| {
                    batch
                        .iter()
                        .find(|e| e.uuid == *uuid)
                        .map(|e| e.fqn.clone())
                })
            })
            .collect();
        targets.sort();
        targets
    }

    /// Issue #34 (knot-lite): the consumer's own `Tool`, whose `handle` is
    /// generated by a macro and so not indexed, must not bind
    /// `Tool::handle(..)` to the dependency's same-named `Tool::handle`, not
    /// even when `handle` is declared nowhere else. A type only the
    /// dependency declares still resolves across repositories.
    #[test]
    fn test_local_type_shadows_dependency_homonym() {
        let local_tool = mock_resolution_entity_with_kind(
            "Tool",
            "lite::tools::Tool",
            None,
            "src/tools.rs",
            EntityKind::RustStruct,
        );
        let mut dispatch = mock_resolution_entity_with_kind(
            "dispatch",
            "lite::dispatch",
            None,
            "src/main.rs",
            EntityKind::RustFunction,
        );
        dispatch.reference_intents = vec![
            receiver_call("handle", "Tool"),
            receiver_call("ping", "Shared"),
        ];
        let dependencies = [
            ("core::tools::Tool::handle", "handle"),
            ("core::tools::Tool", "Tool"),
            ("core::Shared::ping", "ping"),
        ];
        assert_eq!(
            cross_repo_targets(vec![local_tool, dispatch], 1, &dependencies, &[]),
            vec!["dep:core::Shared::ping"]
        );
    }

    /// The Java variant: the local `AuditLog` is declared in a file outside
    /// the batch (known from the graph). A declared-type receiver
    /// (`AuditLog`), an untyped one (`auditLog`) and a homonym `record` of an
    /// unrelated local class must all stay unresolved.
    #[test]
    fn test_local_type_from_graph_shadows_dependency_homonym() {
        let mut audit = java_method("com.app.AuditController", "audit", "(String event)");
        audit.reference_intents = vec![receiver_call("record", "AuditLog")];
        let mut audit_untyped = java_method("com.app.AuditController", "auditUntyped", "()");
        audit_untyped.reference_intents = vec![receiver_call("record", "auditLog")];
        let other = java_method("com.app.Recorder", "record", "(String event)");
        let dependencies = [("com.lib.AuditLog.record", "record")];
        for caller in [0, 1] {
            let batch = vec![audit.clone(), audit_untyped.clone(), other.clone()];
            assert!(
                cross_repo_targets(batch, caller, &dependencies, &["AuditLog"]).is_empty(),
                "caller {caller}"
            );
        }
    }

    /// Without a local type of that name, the dependency member is the only
    /// sensible target and keeps resolving (the existing cross-repo
    /// behaviour).
    #[test]
    fn test_dependency_type_resolves_without_local_homonym() {
        let mut audit = java_method("com.app.AuditController", "audit", "(String event)");
        audit.reference_intents = vec![receiver_call("record", "AuditLog")];
        let dependencies = [("com.lib.AuditLog.record", "record")];
        assert_eq!(
            cross_repo_targets(vec![audit], 0, &dependencies, &[]),
            vec!["dep:com.lib.AuditLog.record"]
        );
    }

    /// Issue #32: a receiver of a type no indexed repository declares (JDK,
    /// standard library, third-party package) never binds to the only
    /// repository method sharing the callee's name, whether the type is
    /// named statically (`String.valueOf`), through a field's declared type
    /// (`ModelMapper`) or by a qualified name.
    #[test]
    fn test_external_type_receiver_skips_unique_homonym() {
        for (receiver, method) in [
            ("String", "valueOf"),
            ("ModelMapper", "map"),
            ("java.util.Objects", "requireNonNull"),
            ("std::string::String", "from"),
        ] {
            let mut caller = java_method("com.app.ExampleResource", "read", "(Entity e)");
            caller.reference_intents = vec![receiver_call(method, receiver)];
            let homonym = java_method("com.other.SomeEventMapper", method, "(Object value)");
            let mut entities = vec![caller, homonym];
            resolve_reference_intents(&mut entities);
            assert!(entities[0].relationships.is_empty(), "{receiver}.{method}");
        }
    }

    /// A capitalized receiver naming an indexed entity (a C# property) is
    /// not known to be external, and a same-file homonym (`Self::build()`)
    /// still wins: both keep the fallback.
    #[test]
    fn test_indexed_or_same_file_receiver_keeps_homonym_fallback() {
        let mut place = mock_resolution_entity_with_kind(
            "Place",
            "Shop.OrderService.Place",
            Some("OrderService"),
            "src/OrderService.cs",
            EntityKind::CSharpMethod,
        );
        place.reference_intents = vec![receiver_call("Save", "Repository")];
        let property = mock_resolution_entity_with_kind(
            "Repository",
            "Shop.OrderService.Repository",
            Some("OrderService"),
            "src/OrderService.cs",
            EntityKind::CSharpProperty,
        );
        let save = mock_resolution_entity_with_kind(
            "Save",
            "Shop.OrderRepository.Save",
            Some("OrderRepository"),
            "src/OrderRepository.cs",
            EntityKind::CSharpMethod,
        );
        let save_uuid = save.uuid;
        let mut entities = vec![place, property, save];
        resolve_reference_intents(&mut entities);
        assert_eq!(
            entities[0].relationships,
            vec![(save_uuid, RelationshipType::Calls)]
        );

        let mut checkout = mock_resolution_entity_with_kind(
            "checkout",
            "shop::Cart::checkout",
            Some("Cart"),
            "src/cart.rs",
            EntityKind::RustFunction,
        );
        checkout.reference_intents = vec![receiver_call("build", "Self")];
        let build = mock_resolution_entity_with_kind(
            "build",
            "shop::Cart::build",
            Some("Cart"),
            "src/cart.rs",
            EntityKind::RustFunction,
        );
        let build_uuid = build.uuid;
        let other = mock_resolution_entity_with_kind(
            "build",
            "shop::Order::build",
            Some("Order"),
            "src/order.rs",
            EntityKind::RustFunction,
        );
        let mut entities = vec![checkout, build, other];
        resolve_reference_intents(&mut entities);
        assert_eq!(
            entities[0].relationships,
            vec![(build_uuid, RelationshipType::Calls)]
        );
    }

    /// Java reaches a Kotlin `object` through its synthetic `INSTANCE`: the
    /// unindexed last segment is not external because `StringUtils` is
    /// indexed, so the receiver chain still binds the call.
    #[test]
    fn test_indexed_receiver_segment_keeps_receiver_chain() {
        let mut greet = java_method("com.example.java.JavaUser", "greet", "(String name)");
        greet.reference_intents = vec![receiver_call("capitalize", "StringUtils.INSTANCE")];
        let object = mock_resolution_entity_with_kind(
            "StringUtils",
            "com.example.kotlin.StringUtils",
            None,
            "src/StringUtils.kt",
            EntityKind::KotlinObject,
        );
        let capitalize = mock_resolution_entity_at(
            "capitalize",
            "com.example.kotlin.StringUtils.capitalize",
            Some("StringUtils"),
            "src/StringUtils.kt",
        );
        let other = java_method("com.example.text.Words", "capitalize", "(String word)");
        let capitalize_uuid = capitalize.uuid;
        let mut entities = vec![greet, object, capitalize, other];
        resolve_reference_intents(&mut entities);
        assert_eq!(
            entities[0].relationships,
            vec![(capitalize_uuid, RelationshipType::Calls)]
        );
    }

    /// `<package>/<Class>.java` for a JVM FQN `<package>.<Class>[.<member>]`.
    fn jvm_entity(fqn: &str, class_fqn: &str, kind: EntityKind) -> ResolutionEntity {
        let (package, class) = class_fqn.rsplit_once('.').unwrap();
        let name = fqn.rsplit('.').next().unwrap();
        let enclosing = (fqn != class_fqn).then_some(class);
        mock_resolution_entity_with_kind(
            name,
            fqn,
            enclosing,
            &format!("src/{}/{class}.java", package.replace('.', "/")),
            kind,
        )
    }

    /// `com.a.Config` and `com.b.Config` both declare `load`; `reset` is
    /// declared by `com.a.Config` and inherited by `com.b.Config` from
    /// `com.b.Base`.
    fn config_homonyms() -> Vec<ResolutionEntity> {
        let mut b_config = jvm_entity("com.b.Config", "com.b.Config", EntityKind::Class);
        b_config.reference_intents.push(ReferenceIntent::Extends {
            parent: "Base".to_string(),
            line: 1,
        });
        vec![
            jvm_entity("com.a.Config", "com.a.Config", EntityKind::Class),
            jvm_entity("com.a.Config.load", "com.a.Config", EntityKind::Method),
            jvm_entity("com.a.Config.reset", "com.a.Config", EntityKind::Method),
            b_config,
            jvm_entity("com.b.Config.load", "com.b.Config", EntityKind::Method),
            jvm_entity("com.b.Base", "com.b.Base", EntityKind::Class),
            jvm_entity("com.b.Base.reset", "com.b.Base", EntityKind::Method),
        ]
    }

    /// Resolve `intent` issued by `<package>.Caller.run` (whose file has
    /// `scope`) against [`config_homonyms`]; returns the target FQNs.
    fn scoped_targets(package: &str, scope: ImportScope, intent: ReferenceIntent) -> Vec<String> {
        let mut caller = jvm_entity(
            &format!("{package}.Caller.run"),
            &format!("{package}.Caller"),
            EntityKind::Method,
        );
        caller.import_scope = Some(std::sync::Arc::new(scope));
        caller.reference_intents = vec![intent];
        let mut entities = config_homonyms();
        entities.push(caller);
        resolve_reference_intents(&mut entities);
        let caller = entities.last().unwrap();
        caller
            .relationships
            .iter()
            .map(|(uuid, _)| {
                entities
                    .iter()
                    .find(|e| e.uuid == *uuid)
                    .unwrap()
                    .fqn
                    .clone()
            })
            .collect()
    }

    /// Targets of `zeta.execute()` and `zeta.stop()`, `zeta` typed
    /// `Outer.Zeta`, from a file importing `Outer` as `imported_outer`.
    /// `qa.alpha` and `qa.zed` both declare `Outer.Zeta.execute`; only
    /// `qa.alpha` declares `Outer.Zeta.stop`.
    fn member_type_targets(imported_outer: &str) -> Vec<String> {
        let mut entities = Vec::new();
        for package in ["qa.alpha", "qa.zed"] {
            let outer = format!("{package}.Outer");
            let zeta = format!("{outer}.Zeta");
            entities.push(jvm_entity(&outer, &outer, EntityKind::Class));
            entities.push(jvm_entity(&zeta, &zeta, EntityKind::Class));
            entities.push(jvm_entity(
                &format!("{zeta}.execute"),
                &zeta,
                EntityKind::Method,
            ));
        }
        let alpha_zeta = "qa.alpha.Outer.Zeta";
        entities.push(jvm_entity(
            &format!("{alpha_zeta}.stop"),
            alpha_zeta,
            EntityKind::Method,
        ));
        let mut caller = jvm_entity(
            "qa.client.Client.viaField",
            "qa.client.Client",
            EntityKind::Method,
        );
        caller.import_scope = Some(std::sync::Arc::new(import_scope(
            "qa.client",
            &[("Outer", imported_outer)],
            &[],
        )));
        caller.reference_intents = ["execute", "stop"]
            .map(|method| ReferenceIntent::Call {
                method: method.to_string(),
                receiver: Some("Outer.Zeta".to_string()),
                line: 7,
                arg_count: None,
            })
            .to_vec();
        entities.push(caller);
        resolve_reference_intents(&mut entities);
        let caller = entities.last().unwrap();
        caller
            .relationships
            .iter()
            .map(|(uuid, _)| {
                entities
                    .iter()
                    .find(|e| e.uuid == *uuid)
                    .unwrap()
                    .fqn
                    .clone()
            })
            .collect()
    }

    /// Issue #126: a receiver typed `Outer.Zeta` binds within the member type
    /// of the `Outer` the file imports, never a same-named `Outer.Zeta` of
    /// another package; a member of an external `Outer` binds to nothing.
    #[test]
    fn test_member_type_receiver_resolves_through_the_imported_outer_type() {
        assert_eq!(
            member_type_targets("qa.zed.Outer"),
            ["qa.zed.Outer.Zeta.execute"]
        );
        assert_eq!(
            member_type_targets("qa.alpha.Outer"),
            ["qa.alpha.Outer.Zeta.execute", "qa.alpha.Outer.Zeta.stop"]
        );
        assert!(member_type_targets("org.lib.Outer").is_empty());
    }

    /// Targets of `mapper.convertPayload(e)` (an untyped receiver) issued
    /// from `caller_file` in `package` with `scope`, when the repository
    /// declares `convertPayload` once, as `target_fqn`.
    fn untyped_receiver_targets(
        caller_file: &str,
        scope: Option<ImportScope>,
        receiver: Option<&str>,
        target_fqn: &str,
    ) -> Vec<String> {
        let owner = target_fqn.rsplit_once('.').unwrap().0;
        let mut target = jvm_entity(target_fqn, owner, EntityKind::Method);
        if caller_file.ends_with(".py") {
            target.file_path = "src/other/converter.py".to_string();
        }
        let mut caller = mock_resolution_entity_with_kind(
            "read",
            "com.x.app.Resource.read",
            Some("Resource"),
            caller_file,
            EntityKind::Method,
        );
        caller.import_scope = scope.map(std::sync::Arc::new);
        caller.reference_intents = vec![ReferenceIntent::Call {
            method: "convertPayload".to_string(),
            receiver: receiver.map(str::to_string),
            line: 1,
            arg_count: Some(1),
        }];
        let mut entities = vec![target, caller];
        resolve_reference_intents(&mut entities);
        entities[1]
            .relationships
            .iter()
            .map(|_| entities[0].fqn.clone())
            .collect()
    }

    /// Issue #42: from Java/Kotlin, an untyped receiver binds to the only
    /// same-named method only when its type is visible from the caller's
    /// file; bare calls and other languages keep the name-only fallback.
    #[test]
    fn test_untyped_receiver_needs_visible_target_in_jvm_files() {
        let converter = "com.x.other.EventConverter.convertPayload";
        let java = "src/com/x/app/Resource.java";
        let mapper = Some("mapper");
        let scope = |imports: &[(&str, &str)], wildcards: &[&str]| {
            Some(import_scope("com.x.app", imports, wildcards))
        };
        assert!(untyped_receiver_targets(java, scope(&[], &[]), mapper, converter).is_empty());
        for visible in [
            scope(&[("EventConverter", "com.x.other.EventConverter")], &[]),
            scope(&[], &["com.x.other"]),
            Some(import_scope("com.x.other", &[], &[])),
        ] {
            assert_eq!(
                untyped_receiver_targets(java, visible, mapper, converter),
                vec![converter]
            );
        }
        // A subpackage is not the caller's package.
        assert!(
            untyped_receiver_targets(
                java,
                Some(import_scope("com.x", &[], &[])),
                mapper,
                converter
            )
            .is_empty()
        );
        // A method of a type nested in an imported type.
        let nested = "com.x.other.Outer.Inner.convertPayload";
        assert_eq!(
            untyped_receiver_targets(
                java,
                scope(&[("Outer", "com.x.other.Outer")], &[]),
                mapper,
                nested
            ),
            vec![nested]
        );
        // A Kotlin top-level function imported by name.
        let top_level = "com.x.util.convertPayload";
        assert_eq!(
            untyped_receiver_targets(
                "src/com/x/app/Resource.kt",
                scope(&[("convertPayload", top_level)], &[]),
                mapper,
                top_level
            ),
            vec![top_level]
        );
        // Bare calls (static imports are not in the scope) and languages
        // without an import scope keep the name-only fallback.
        assert_eq!(
            untyped_receiver_targets(java, scope(&[], &[]), None, converter),
            vec![converter]
        );
        assert_eq!(
            untyped_receiver_targets("src/app/resource.py", None, mapper, converter),
            vec![converter]
        );
    }

    fn import_scope(package: &str, imports: &[(&str, &str)], wildcards: &[&str]) -> ImportScope {
        ImportScope {
            package: Some(package.to_string()),
            imports: imports
                .iter()
                .map(|(local, fqn)| (local.to_string(), fqn.to_string()))
                .collect(),
            wildcards: wildcards.iter().map(|w| w.to_string()).collect(),
            ..ImportScope::default()
        }
    }

    /// Issue #45: a call on a type with homonyms in other packages binds to
    /// the one the caller's file imports (by name or Kotlin alias), else to
    /// its own package's, else to an on-demand import's — for declared-type
    /// receivers (`Config`) and untyped ones named after the type (`config`).
    #[test]
    fn test_imports_pick_the_homonym_type() {
        let b_import = [("Config", "com.b.Config")];
        for (package, scope, receiver) in [
            ("com.app", import_scope("com.app", &b_import, &[]), "Config"),
            ("com.app", import_scope("com.app", &b_import, &[]), "config"),
            (
                "com.app",
                import_scope("com.app", &[("BConfig", "com.b.Config")], &[]),
                "BConfig",
            ),
            ("com.b", import_scope("com.b", &[], &[]), "Config"),
            (
                "com.app",
                import_scope("com.app", &[], &["com.b"]),
                "Config",
            ),
        ] {
            assert_eq!(
                scoped_targets(package, scope, receiver_call("load", receiver)),
                vec!["com.b.Config.load"],
                "{package} {receiver}"
            );
        }
    }

    /// The imported type's own supertypes are walked: `reset` binds to
    /// `com.b.Base.reset`, never to the homonym `com.a.Config.reset`.
    #[test]
    fn test_imported_type_walks_its_own_supertypes() {
        assert_eq!(
            scoped_targets(
                "com.app",
                import_scope("com.app", &[("Config", "com.b.Config")], &[]),
                receiver_call("reset", "Config")
            ),
            vec!["com.b.Base.reset"]
        );
    }

    /// An import of a type no indexed repository declares pins the call to
    /// that external type: no repository homonym is bound.
    #[test]
    fn test_external_import_binds_no_homonym() {
        for receiver in ["Config", "config"] {
            assert!(
                scoped_targets(
                    "com.app",
                    import_scope("com.app", &[("Config", "org.lib.Config")], &[]),
                    receiver_call("reset", receiver)
                )
                .is_empty(),
                "{receiver}"
            );
        }
    }

    /// Type references follow the same imports: `Config` is ambiguous
    /// without them and the imported one with them.
    #[test]
    fn test_imports_pick_the_referenced_homonym_type() {
        let type_ref = || ReferenceIntent::TypeReference {
            type_name: "Config".to_string(),
            line: 1,
        };
        assert_eq!(
            scoped_targets(
                "com.app",
                import_scope("com.app", &[("Config", "com.b.Config")], &[]),
                type_ref()
            ),
            vec!["com.b.Config"]
        );
        assert!(scoped_targets("com.app", ImportScope::default(), type_ref()).is_empty());
    }

    /// A Java method `<class_fqn>.<name><params>` declared in `<Class>.java`.
    fn java_method(class_fqn: &str, name: &str, params: &str) -> ResolutionEntity {
        let class = class_fqn.rsplit('.').next().unwrap();
        let mut entity = mock_resolution_entity_at(
            name,
            &format!("{class_fqn}.{name}"),
            Some(class),
            &format!("src/{class}.java"),
        );
        entity.signature = Some(params.to_string());
        entity
    }

    /// Resolve one call `<receiver>.<method>(<arg_count> args)` issued from
    /// `com.app.App.main` and return the signature + FQN of every target.
    fn overload_targets(
        targets: Vec<ResolutionEntity>,
        receiver: &str,
        method: &str,
        arg_count: usize,
    ) -> Vec<String> {
        let mut caller = java_method("com.app.App", "main", "()");
        if targets
            .iter()
            .any(|target| target.file_path.ends_with(".ts"))
        {
            caller.file_path = "src/app.ts".to_string();
        }
        caller.reference_intents.push(ReferenceIntent::Call {
            method: method.to_string(),
            receiver: Some(receiver.to_string()),
            line: 1,
            arg_count: Some(arg_count),
        });
        let mut entities = targets;
        entities.push(caller);
        resolve_reference_intents(&mut entities);
        let caller = entities.last().unwrap();
        caller
            .relationships
            .iter()
            .filter_map(|(uuid, _)| entities.iter().find(|e| e.uuid == *uuid))
            .map(|e| format!("{}{}", e.fqn, e.signature.as_deref().unwrap_or("")))
            .collect()
    }

    /// Issue #35: overloads share one FQN and `fqn_to_uuid` keeps only the
    /// last one declared. With the wrong-arity overload last, the call used
    /// to bind to a same-name/same-arity method of an unrelated class (or to
    /// the wrong overload), depending on random UUID order. Both declaration
    /// orders, repeated so a lucky UUID order cannot hide the bug.
    #[test]
    fn test_overload_disambiguation_stays_in_receiver_class() {
        for wrong_arity_last in [true, false] {
            for _ in 0..20 {
                let pair = java_method("com.x.Foo", "bar", "(int a, int b)");
                let single = java_method("com.x.Foo", "bar", "(int a)");
                let mut targets = vec![java_method("com.other.Other", "bar", "(int a, int b)")];
                if wrong_arity_last {
                    targets.extend([pair, single]);
                } else {
                    targets.extend([single, pair]);
                }
                assert_eq!(
                    overload_targets(targets, "Foo", "bar", 2),
                    vec!["com.x.Foo.bar(int a, int b)"],
                    "wrong_arity_last={wrong_arity_last}"
                );
            }
        }
    }

    /// An untyped lowercase receiver (`foo.bar(1, 2)` → `Foo.bar`) matched by
    /// FQN segment still picks the overload with the call's arity.
    #[test]
    fn test_overload_disambiguation_on_untyped_receiver() {
        for _ in 0..20 {
            let targets = vec![
                java_method("com.x.Foo", "bar", "(int a, int b)"),
                java_method("com.x.Foo", "bar", "(int a)"),
            ];
            assert_eq!(
                overload_targets(targets, "foo", "bar", 2),
                vec!["com.x.Foo.bar(int a, int b)"]
            );
        }
    }

    /// An overload with the call's arity inherited from a supertype wins over
    /// the receiver's own different-arity overload, and a same-named method
    /// of an unrelated class never does.
    #[test]
    fn test_overload_disambiguation_walks_supertypes() {
        for _ in 0..20 {
            let mut child_class = mock_resolution_entity_with_kind(
                "Child",
                "com.x.Child",
                None,
                "src/Child.java",
                EntityKind::Class,
            );
            child_class
                .reference_intents
                .push(ReferenceIntent::Extends {
                    parent: "com.x.Base".to_string(),
                    line: 1,
                });
            let targets = vec![
                java_method("com.other.Other", "scale", "(int a, int b)"),
                java_method("com.x.Base", "scale", "(int a, int b)"),
                child_class,
                java_method("com.x.Child", "scale", "(int a)"),
            ];
            assert_eq!(
                overload_targets(targets, "Child", "scale", 2),
                vec!["com.x.Base.scale(int a, int b)"]
            );
        }
    }

    /// Issue #41: `this.url()` in a subclass binds to the method inherited
    /// from its superclass, even when an unrelated class declares a
    /// same-named method — through every supertype level, nearest first.
    #[test]
    fn test_this_call_walks_supertypes() {
        let ts_class = |name: &str, parent: Option<&str>| {
            let mut class = mock_resolution_entity_with_kind(
                name,
                name,
                None,
                &format!("src/{name}.ts"),
                EntityKind::Class,
            );
            if let Some(parent) = parent {
                class.reference_intents.push(ReferenceIntent::Extends {
                    parent: parent.to_string(),
                    line: 1,
                });
            }
            class
        };
        let ts_method = |class: &str, name: &str| {
            mock_resolution_entity_at(
                name,
                &format!("{class}.{name}"),
                Some(class),
                &format!("src/{class}.ts"),
            )
        };
        let mut delete_cookie = ts_method("CdpPage", "deleteCookie");
        delete_cookie.reference_intents = vec![receiver_call("url", "this")];
        let mut reload = ts_method("CdpPage", "reload");
        reload.reference_intents = vec![receiver_call("close", "this")];
        let page_url = ts_method("Page", "url");
        let base_close = ts_method("Base", "close");
        let (page_url_uuid, base_close_uuid) = (page_url.uuid, base_close.uuid);
        let mut entities = vec![
            delete_cookie,
            reload,
            ts_class("CdpPage", Some("Page")),
            ts_class("Page", Some("Base")),
            ts_class("Base", None),
            ts_class("Frame", None),
            page_url,
            base_close,
            ts_method("Frame", "url"),
            ts_method("Frame", "close"),
        ];
        resolve_reference_intents(&mut entities);
        assert_eq!(
            entities[0].relationships,
            vec![(page_url_uuid, RelationshipType::Calls)]
        );
        assert_eq!(
            entities[1].relationships,
            vec![(base_close_uuid, RelationshipType::Calls)]
        );
    }

    /// Issue #89: an incremental run re-parsing only the subclass still binds
    /// `this.url()` to the grandparent's method. The parent and the
    /// grandparent are read from the graph, the parent's supertype through
    /// its stored `EXTENDS` edge, so the walk does not stop at the parent
    /// and leave the call to the homonym `Frame.url`.
    #[test]
    fn test_this_call_walks_supertypes_outside_the_batch() {
        use crate::db::graph::EntityMappings;
        use crate::pipeline::ingest::resolve::resolve_reference_intents_with_mappings;

        let mut cdp_page = mock_resolution_entity_with_kind(
            "CdpPage",
            "CdpPage",
            None,
            "src/CdpPage.ts",
            EntityKind::Class,
        );
        cdp_page.reference_intents.push(ReferenceIntent::Extends {
            parent: "MidPage".to_string(),
            line: 3,
        });
        let mut run =
            mock_resolution_entity_at("run", "CdpPage.run", Some("CdpPage"), "src/CdpPage.ts");
        run.reference_intents = vec![receiver_call("url", "this")];
        let (mid_page, page, page_url, frame_url) = (
            uuid::Uuid::new_v4(),
            uuid::Uuid::new_v4(),
            uuid::Uuid::new_v4(),
            uuid::Uuid::new_v4(),
        );
        let stored = [
            ("MidPage", "MidPage", mid_page),
            ("Page", "Page", page),
            ("url", "Page.url", page_url),
            ("url", "Frame.url", frame_url),
        ];
        let mut mappings = EntityMappings::default();
        for (name, fqn, uuid) in stored {
            mappings.fqn_to_uuid.insert(fqn.to_string(), uuid);
            mappings
                .name_to_uuids
                .entry(name.to_string())
                .or_default()
                .push(uuid);
        }
        mappings
            .extends_map
            .insert("MidPage".to_string(), vec!["Page".to_string()]);

        let mut entities = vec![run, cdp_page];
        resolve_reference_intents_with_mappings(&mut entities, mappings);

        assert_eq!(
            entities[0].relationships,
            vec![(page_url, RelationshipType::Calls)]
        );
    }

    /// Overloads span the class hierarchy only in Java, Kotlin, Groovy and C#.
    /// In TypeScript a subclass method replaces the inherited one whatever
    /// its arity, so the receiver's own method is kept (issue #38).
    #[test]
    fn test_overload_disambiguation_typescript_keeps_own_method() {
        for _ in 0..20 {
            let ts_method = |class: &str, params: &str| {
                let mut e = mock_resolution_entity_at(
                    "scale",
                    &format!("{class}.scale"),
                    Some(class),
                    &format!("src/{class}.ts"),
                );
                e.signature = Some(params.to_string());
                e
            };
            let mut child_class = mock_resolution_entity_with_kind(
                "Child",
                "Child",
                None,
                "src/Child.ts",
                EntityKind::Class,
            );
            child_class
                .reference_intents
                .push(ReferenceIntent::Extends {
                    parent: "Base".to_string(),
                    line: 1,
                });
            let targets = vec![
                ts_method("Base", "(a: number, b: number)"),
                child_class,
                ts_method("Child", "(a: number, b?: number)"),
            ];
            assert_eq!(
                overload_targets(targets, "Child", "scale", 2),
                vec!["Child.scale(a: number, b?: number)"]
            );
        }
    }

    /// With no overload of the call's arity in the receiver class or its
    /// supertypes, the receiver's own method is kept instead of jumping to
    /// another class (varargs, defaults and unparsed signatures land here).
    #[test]
    fn test_overload_disambiguation_keeps_candidate_without_match() {
        for _ in 0..20 {
            let targets = vec![
                java_method("com.other.Other", "log", "(String a, String b)"),
                java_method("com.x.Foo", "log", "(String... parts)"),
            ];
            assert_eq!(
                overload_targets(targets, "Foo", "log", 2),
                vec!["com.x.Foo.log(String... parts)"]
            );
        }
    }

    /// A method declared in `file_path` with `params`, called with
    /// `call_arity` arguments from `caller_file` without a receiver: the FQN
    /// of every target it binds to.
    fn bare_call_targets(
        caller_file: &str,
        file_path: &str,
        params: &str,
        call_arity: usize,
    ) -> Vec<String> {
        let mut caller = mock_resolution_entity_at("main", "app.main", None, caller_file);
        if caller_file != file_path {
            caller.import_scope = Some(std::sync::Arc::new(ImportScope {
                module_bindings: vec!["helper".to_string()],
                ..ImportScope::default()
            }));
        }
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "helper".to_string(),
            receiver: None,
            line: 1,
            arg_count: Some(call_arity),
        });
        let mut helper = mock_resolution_entity_at("helper", "lib.helper", None, file_path);
        helper.signature = Some(params.to_string());
        let mut entities = vec![helper, caller];
        resolve_reference_intents(&mut entities);
        entities[1]
            .relationships
            .iter()
            .filter_map(|(uuid, _)| entities.iter().find(|e| e.uuid == *uuid))
            .map(|e| e.fqn.clone())
            .collect()
    }

    /// The files of the `helper` functions a bare `helper()` call of
    /// `caller_file` binds to, `caller_file` importing `helper` from each
    /// specifier of `specifiers` and every file of `declared_in` declaring a
    /// `helper` function.
    fn imported_helper_targets(
        caller_file: &str,
        specifiers: &[&str],
        declared_in: &[&str],
    ) -> Vec<String> {
        let mut caller = mock_resolution_entity_with_kind(
            "useA",
            "useA",
            None,
            caller_file,
            EntityKind::Function,
        );
        caller.import_scope = Some(std::sync::Arc::new(ImportScope {
            module_bindings: vec!["helper".to_string()],
            module_sources: specifiers
                .iter()
                .map(|specifier| ("helper".to_string(), specifier.to_string()))
                .collect(),
            ..ImportScope::default()
        }));
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "helper".to_string(),
            receiver: None,
            line: 1,
            arg_count: Some(0),
        });
        let mut entities = vec![caller];
        entities.extend(declared_in.iter().map(|file| {
            mock_resolution_entity_with_kind("helper", "helper", None, file, EntityKind::Function)
        }));
        resolve_reference_intents(&mut entities);
        let mut files: Vec<String> = entities[0]
            .relationships
            .iter()
            .filter_map(|(uuid, _)| entities.iter().find(|e| e.uuid == *uuid))
            .map(|e| e.file_path.clone())
            .collect();
        files.sort();
        files
    }

    /// Issue #140: a bare call to an imported function binds into the module
    /// the import names, never to a same-named function of an unrelated file,
    /// whichever file sorts first and however the module is written.
    #[test]
    fn test_js_bare_call_binds_into_the_imported_module() {
        for _ in 0..20 {
            for specifier in ["./a.js", "./a"] {
                for unrelated in ["local.js", "zz.js"] {
                    assert_eq!(
                        imported_helper_targets("esm.js", &[specifier], &["a.js", unrelated]),
                        vec!["a.js"],
                        "{specifier} beside {unrelated}"
                    );
                }
            }
            // CommonJS, a parent directory, a TypeScript source imported as `.js`.
            assert_eq!(
                imported_helper_targets("src/cjs.js", &["./b.js"], &["src/local.js", "src/b.js"]),
                vec!["src/b.js"]
            );
            assert_eq!(
                imported_helper_targets(
                    "src/app/main.ts",
                    &["../lib/util.js"],
                    &["src/app/helper.ts", "src/lib/util.ts"]
                ),
                vec!["src/lib/util.ts"]
            );
        }
    }

    /// Issue #140: a module that does not declare the function may re-export
    /// it from its directory (`./lib` → `lib/index.js` → `lib/impl.js`); one
    /// that neither declares it nor has such a directory binds nothing.
    #[test]
    fn test_js_bare_call_through_a_barrel_stays_in_its_directory() {
        assert_eq!(
            imported_helper_targets("main.js", &["./lib"], &["lib/impl.js", "local.js"]),
            vec!["lib/impl.js"]
        );
        assert_eq!(
            imported_helper_targets("main.js", &["./lib"], &["lib/index.js", "lib/impl.js"]),
            vec!["lib/index.js"]
        );
        assert!(imported_helper_targets("main.js", &["./a.js"], &["local.js"]).is_empty());
        assert!(imported_helper_targets("main.js", &["../out.js"], &["local.js"]).is_empty());
    }

    /// The FQNs a Rust call to `helper` through `module_path` (the receiver
    /// the parser keeps, `<path>::`) binds to, among `declared` functions.
    fn rust_module_path_call_targets(module_path: &str, declared: &[&str]) -> Vec<String> {
        rust_path_call_targets(
            ReferenceIntent::Call {
                method: "helper".to_string(),
                receiver: Some(module_path.to_string()),
                line: 2,
                arg_count: None,
            },
            declared,
        )
    }

    /// The FQNs `call`, made by a function of the crate `app`, binds to
    /// among the `declared` functions `helper`.
    fn rust_path_call_targets(call: ReferenceIntent, declared: &[&str]) -> Vec<String> {
        let mut caller = mock_resolution_entity_with_kind(
            "via_path",
            "app::via_path",
            None,
            "crates/app/src/lib.rs",
            EntityKind::RustFunction,
        );
        caller.reference_intents.push(call);
        let mut entities = vec![caller];
        entities.extend(declared.iter().map(|fqn| {
            let file = format!("crates/{}/src/lib.rs", fqn.split("::").next().unwrap());
            mock_resolution_entity_with_kind("helper", fqn, None, &file, EntityKind::RustFunction)
        }));
        resolve_reference_intents(&mut entities);
        entities[0]
            .relationships
            .iter()
            .filter_map(|(uuid, _)| entities.iter().find(|e| e.uuid == *uuid))
            .map(|e| e.fqn.clone())
            .collect()
    }

    /// Issue #150: a call through a module path binds to the function of
    /// that FQN beside a homonym of another crate; a re-export binds within
    /// the crate the path names; a module outside the index keeps the name
    /// lookup.
    #[test]
    fn test_rust_call_through_a_module_path_binds_its_fqn() {
        let homonyms = ["corea::util::helper", "coreb::util::helper"];
        assert_eq!(
            rust_module_path_call_targets("coreb::util::", &homonyms),
            ["coreb::util::helper"]
        );
        assert_eq!(
            rust_module_path_call_targets("corea::util::", &homonyms),
            ["corea::util::helper"]
        );
        // `pub use util::helper;` at the root of coreb.
        assert_eq!(
            rust_module_path_call_targets("coreb::", &homonyms),
            ["coreb::util::helper"]
        );
        // Neither crate is the module's: the homonyms stay ambiguous; a
        // single function keeps binding by name.
        assert!(rust_module_path_call_targets("std::mem::", &homonyms).is_empty());
        assert_eq!(
            rust_module_path_call_targets("other::", &["coreb::util::helper"]),
            ["coreb::util::helper"]
        );
    }

    /// Issue #202: a module path followed by generic arguments binds as the
    /// plain one does, except that a path out of the index binds nothing:
    /// neither a homonym nor the only function of that name.
    #[test]
    fn test_rust_generic_path_call_never_binds_by_name_alone() {
        let targets = |module_path: &str, declared: &[&str]| {
            rust_path_call_targets(
                ReferenceIntent::RustGenericPathCall {
                    function: "helper".to_string(),
                    module_path: module_path.to_string(),
                    line: 2,
                },
                declared,
            )
        };
        let homonyms = ["corea::util::helper", "coreb::util::helper"];
        assert_eq!(targets("coreb::util::", &homonyms), ["coreb::util::helper"]);
        // `pub use util::helper;` at the root of coreb.
        assert_eq!(targets("coreb::", &homonyms), ["coreb::util::helper"]);
        // `util`, brought in by a glob import, unless two modules match.
        assert_eq!(
            targets("util::", &["app::util::helper", "app::helper"]),
            ["app::util::helper"]
        );
        assert!(targets("util::", &homonyms).is_empty());
        // `serde_yaml::helper::<T>()`.
        assert!(targets("serde_yaml::", &["app::helper"]).is_empty());
        assert!(targets("yaml::", &["app::serde_yaml::helper"]).is_empty());
    }

    /// Issue #202: a crate of the index may re-export the function of
    /// another one (`pub use corea::helper;` in `core-facade`).
    #[test]
    fn test_rust_generic_path_call_through_an_indexed_crate() {
        let call = |module_path: &str| {
            let mut caller = mock_resolution_entity_with_kind(
                "via_path",
                "app::via_path",
                None,
                "app/src/lib.rs",
                EntityKind::RustFunction,
            );
            caller
                .reference_intents
                .push(ReferenceIntent::RustGenericPathCall {
                    function: "helper".to_string(),
                    module_path: module_path.to_string(),
                    line: 2,
                });
            let helper = mock_resolution_entity_with_kind(
                "helper",
                "corea::helper",
                None,
                "corea/src/lib.rs",
                EntityKind::RustFunction,
            );
            let package = |name: &str, kind: EntityKind| {
                let fqn = format!("cargo:{name}:1.0");
                mock_resolution_entity_with_kind(name, &fqn, None, "Cargo.toml", kind)
            };
            let mut entities = vec![
                caller,
                helper,
                package("core-facade", EntityKind::CargoPackage),
                package("serde", EntityKind::BuildDependency),
            ];
            resolve_reference_intents(&mut entities);
            entities[0].relationships == [(entities[1].uuid, RelationshipType::Calls)]
        };
        assert!(call("core_facade::"));
        assert!(!call("serde::"));
    }

    /// The `file:name` of the functions a bare `h()` call of `main.js` binds
    /// to, `main.js` importing `helper` as `h` from `specifier` and each
    /// `(file, name)` of `declared` declaring a function.
    fn renamed_import_targets(specifier: &str, declared: &[(&str, &str)]) -> Vec<String> {
        let mut caller = mock_resolution_entity_with_kind(
            "useAlias",
            "useAlias",
            None,
            "main.js",
            EntityKind::Function,
        );
        caller.import_scope = Some(std::sync::Arc::new(ImportScope {
            module_bindings: vec!["h".to_string()],
            module_sources: vec![("h".to_string(), specifier.to_string())],
            imported_names: vec![("h".to_string(), "helper".to_string())],
            ..ImportScope::default()
        }));
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "h".to_string(),
            receiver: None,
            line: 1,
            arg_count: Some(0),
        });
        let mut entities = vec![caller];
        entities.extend(declared.iter().map(|(file, name)| {
            mock_resolution_entity_with_kind(name, name, None, file, EntityKind::Function)
        }));
        resolve_reference_intents(&mut entities);
        entities[0]
            .relationships
            .iter()
            .filter_map(|(uuid, _)| entities.iter().find(|e| e.uuid == *uuid))
            .map(|e| format!("{}:{}", e.file_path, e.name))
            .collect()
    }

    /// Issue #149: a call through a renamed import (`import { helper as h }`,
    /// `const { helper: h } = require(…)`) binds to the module's `helper`:
    /// not to an `h` the module also declares, nor to the caller's own
    /// `helper` (the usual reason to rename), nor to an unrelated `helper`.
    #[test]
    fn test_js_call_through_a_renamed_import_binds_the_imported_name() {
        for specifier in ["./a.js", "./a"] {
            assert_eq!(
                renamed_import_targets(specifier, &[("a.js", "helper")]),
                vec!["a.js:helper"]
            );
            assert_eq!(
                renamed_import_targets(
                    specifier,
                    &[
                        ("a.js", "h"),
                        ("main.js", "helper"),
                        ("local.js", "helper"),
                        ("a.js", "helper"),
                        ("zz.js", "helper"),
                    ]
                ),
                vec!["a.js:helper"],
                "{specifier}"
            );
        }
        // A barrel re-exporting it from its directory.
        assert_eq!(
            renamed_import_targets("./lib", &[("lib/impl.js", "helper"), ("x.js", "helper")]),
            vec!["lib/impl.js:helper"]
        );
        // A module that declares no `helper` binds nothing, an unrelated `h`
        // included.
        assert!(renamed_import_targets("./a.js", &[("other.js", "h")]).is_empty());
    }

    /// A package or a path alias names no file: the imported name keeps
    /// binding by name, as before issue #140.
    #[test]
    fn test_js_bare_call_from_a_package_keeps_the_name_lookup() {
        for specifier in ["@/lib/a", "lodash"] {
            assert_eq!(
                imported_helper_targets("main.js", &[specifier], &["src/lib/a.js"]),
                vec!["src/lib/a.js"],
                "{specifier}"
            );
        }
    }

    /// Issue #38: JavaScript never enforces arity, so neither a JS caller's
    /// argument count nor a JS target's declared parameters rule a candidate
    /// out. TypeScript does enforce it.
    #[test]
    fn test_javascript_arity_is_never_binding() {
        assert_eq!(
            bare_call_targets("src/a.js", "src/a.js", "(a, b)", 1),
            vec!["lib.helper"]
        );
        assert_eq!(
            bare_call_targets("src/a.ts", "src/b.mjs", "(a, b)", 1),
            vec!["lib.helper"]
        );
        assert!(bare_call_targets("src/a.ts", "src/a.ts", "(a: number, b: number)", 1).is_empty());
    }

    /// A trailing array parameter of a Groovy method is a varargs parameter;
    /// in Java it is a plain array.
    #[test]
    fn test_groovy_trailing_array_parameter_is_varargs() {
        assert_eq!(
            bare_call_targets(
                "src/A.groovy",
                "src/A.groovy",
                "void helper(String[] parts)",
                3
            ),
            vec!["lib.helper"]
        );
        assert!(bare_call_targets("src/A.java", "src/A.java", "(String[] parts)", 3).is_empty());
    }

    /// A varargs method accepts any arity: the arity filter of the homonym
    /// fallback never rules it out, and an exact-arity overload beats it.
    #[test]
    fn test_varargs_method_is_never_ruled_out_by_arity() {
        for _ in 0..20 {
            let mut caller = java_method("com.app.App", "main", "()");
            caller.reference_intents.push(ReferenceIntent::Call {
                method: "format".to_string(),
                receiver: None,
                line: 1,
                arg_count: Some(3),
            });
            let varargs = java_method("com.x.Text", "format", "(String fmt, Object... args)");
            let varargs_uuid = varargs.uuid;
            let mut entities = vec![varargs, caller];
            resolve_reference_intents(&mut entities);
            assert_eq!(
                entities[1].relationships,
                vec![(varargs_uuid, RelationshipType::Calls)]
            );

            let targets = vec![
                java_method("com.x.Text", "join", "(String... parts)"),
                java_method("com.x.Text", "join", "(String a, String b)"),
            ];
            assert_eq!(
                overload_targets(targets.clone(), "Text", "join", 2),
                vec!["com.x.Text.join(String a, String b)"]
            );
            assert_eq!(
                overload_targets(targets, "Text", "join", 3),
                vec!["com.x.Text.join(String... parts)"],
                "only the varargs overload accepts three arguments"
            );
        }
    }

    /// Target arity comes from the #30 parameter parser: commas inside
    /// generics and annotation arguments do not count as parameters.
    #[test]
    fn test_overload_disambiguation_counts_generic_parameters() {
        for _ in 0..20 {
            let targets = vec![
                java_method("com.x.Foo", "put", "(int a, int b)"),
                java_method("com.x.Foo", "put", "(Map<String, Integer> values)"),
                java_method(
                    "com.x.Foo",
                    "put",
                    "(@Named(\"a\") int a, @Named(\"b\") int b, int c)",
                ),
            ];
            assert_eq!(
                overload_targets(targets.clone(), "Foo", "put", 1),
                vec!["com.x.Foo.put(Map<String, Integer> values)"]
            );
            assert_eq!(
                overload_targets(targets, "Foo", "put", 3),
                vec!["com.x.Foo.put(@Named(\"a\") int a, @Named(\"b\") int b, int c)"]
            );
        }
    }

    // ============================================================
    // Spec: docs/specs/python_constructor_call_resolution.md
    // ClassName(...) must resolve to ClassName.__init__
    // ============================================================

    #[test]
    fn test_python_class_call_redirects_to_init() {
        let foo_class = mock_resolution_entity_with_kind(
            "Foo",
            "mod.Foo",
            None,
            "test/mod.py",
            EntityKind::Class,
        );
        let foo_init = mock_resolution_entity_with_kind(
            "__init__",
            "mod.Foo.__init__",
            Some("Foo"),
            "test/mod.py",
            EntityKind::Method,
        );

        let mut factory = mock_resolution_entity_with_kind(
            "factory",
            "mod.factory",
            None,
            "test/mod.py",
            EntityKind::Function,
        );
        factory.reference_intents.push(ReferenceIntent::Call {
            method: "Foo".to_string(),
            receiver: None,
            line: 10,
            arg_count: None,
        });

        let foo_class_uuid = foo_class.uuid;
        let foo_init_uuid = foo_init.uuid;

        let mut entities = vec![foo_class, foo_init, factory];
        resolve_reference_intents(&mut entities);

        let factory_entity = entities.iter().find(|e| e.name == "factory").unwrap();
        assert!(
            factory_entity
                .relationships
                .contains(&(foo_init_uuid, RelationshipType::Calls)),
            "factory should call Foo.__init__, not Foo"
        );
        assert!(
            !factory_entity
                .relationships
                .contains(&(foo_class_uuid, RelationshipType::Calls)),
            "factory must NOT call the Foo class entity itself"
        );
    }

    #[test]
    fn test_python_class_call_no_init_keeps_class() {
        let bar_class = mock_resolution_entity_with_kind(
            "Bar",
            "mod.Bar",
            None,
            "test/mod.py",
            EntityKind::Class,
        );

        let mut caller = mock_resolution_entity_with_kind(
            "caller",
            "mod.caller",
            None,
            "test/mod.py",
            EntityKind::Function,
        );
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "Bar".to_string(),
            receiver: None,
            line: 5,
            arg_count: None,
        });

        let bar_class_uuid = bar_class.uuid;

        let mut entities = vec![bar_class, caller];
        resolve_reference_intents(&mut entities);

        let caller_entity = entities.iter().find(|e| e.name == "caller").unwrap();
        assert_eq!(caller_entity.relationships.len(), 1);
        assert_eq!(
            caller_entity.relationships[0],
            (bar_class_uuid, RelationshipType::Calls),
            "Class without __init__ must keep the legacy behavior (call goes to class)"
        );
    }

    #[test]
    fn test_python_class_call_inherited_init() {
        let parent_class = mock_resolution_entity_with_kind(
            "Parent",
            "mod.Parent",
            None,
            "test/mod.py",
            EntityKind::Class,
        );
        let parent_init = mock_resolution_entity_with_kind(
            "__init__",
            "mod.Parent.__init__",
            Some("Parent"),
            "test/mod.py",
            EntityKind::Method,
        );
        let mut child_class = mock_resolution_entity_with_kind(
            "Child",
            "mod.Child",
            None,
            "test/mod.py",
            EntityKind::Class,
        );
        child_class
            .reference_intents
            .push(ReferenceIntent::Extends {
                parent: "Parent".to_string(),
                line: 1,
            });

        let mut caller = mock_resolution_entity_with_kind(
            "caller",
            "mod.caller",
            None,
            "test/mod.py",
            EntityKind::Function,
        );
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "Child".to_string(),
            receiver: None,
            line: 20,
            arg_count: None,
        });

        let parent_init_uuid = parent_init.uuid;

        let mut entities = vec![parent_class, parent_init, child_class, caller];
        resolve_reference_intents(&mut entities);

        let caller_entity = entities.iter().find(|e| e.name == "caller").unwrap();
        assert!(
            caller_entity
                .relationships
                .contains(&(parent_init_uuid, RelationshipType::Calls)),
            "Child() with no own __init__ must redirect to Parent.__init__ via inheritance"
        );
    }

    /// Issue #127: `Outer.Worker(1)` runs `Outer.Worker.__init__`, never the
    /// `__init__` of a class nested under the same name in another class.
    #[test]
    fn test_python_nested_class_call_redirects_to_its_own_init() {
        let entity = |name: &str, fqn: &str, class: Option<&str>, kind: EntityKind| {
            mock_resolution_entity_with_kind(name, fqn, class, "test/models.py", kind)
        };
        let mut make_outer = entity("make_outer", "make_outer", None, EntityKind::Function);
        make_outer.reference_intents.push(ReferenceIntent::Call {
            method: "Worker".to_string(),
            receiver: Some("Outer".to_string()),
            line: 14,
            arg_count: Some(1),
        });
        let entities = vec![
            entity("Other", "Other", None, EntityKind::Class),
            entity("Worker", "Other.Worker", Some("Other"), EntityKind::Class),
            entity(
                "__init__",
                "Other.Worker.__init__",
                Some("Worker"),
                EntityKind::Method,
            ),
            entity("Outer", "Outer", None, EntityKind::Class),
            entity("Worker", "Outer.Worker", Some("Outer"), EntityKind::Class),
            entity(
                "__init__",
                "Outer.Worker.__init__",
                Some("Worker"),
                EntityKind::Method,
            ),
            make_outer,
        ];
        let uuid_of = |fqn: &str| entities.iter().find(|e| e.fqn == fqn).unwrap().uuid;
        let (outer_init, other_init) = (
            uuid_of("Outer.Worker.__init__"),
            uuid_of("Other.Worker.__init__"),
        );
        let mut entities = entities;
        resolve_reference_intents(&mut entities);

        let caller = entities.iter().find(|e| e.name == "make_outer").unwrap();
        assert!(
            caller
                .relationships
                .contains(&(outer_init, RelationshipType::Calls)),
            "Outer.Worker(1) must call Outer.Worker.__init__: {:?}",
            caller.relationships
        );
        assert!(
            !caller
                .relationships
                .contains(&(other_init, RelationshipType::Calls)),
            "Outer.Worker(1) must not call Other.Worker.__init__"
        );
    }

    /// Issue #132: `models.Outer.Mid.Leaf(3)` resolves the class through the
    /// longest suffix of its receiver naming a type (`Outer.Mid`), never the
    /// homonym `Other.Mid.Leaf` its last segment alone also matches.
    #[test]
    fn test_python_module_qualified_nested_class_call() {
        let entity = |name: &str, fqn: &str, class: Option<&str>, kind: EntityKind| {
            mock_resolution_entity_with_kind(name, fqn, class, "test/models.py", kind)
        };
        let mut via_module = mock_resolution_entity_with_kind(
            "via_module",
            "via_module",
            None,
            "test/app.py",
            EntityKind::Function,
        );
        via_module.reference_intents.push(ReferenceIntent::Call {
            method: "Leaf".to_string(),
            receiver: Some("models.Outer.Mid".to_string()),
            line: 6,
            arg_count: Some(1),
        });
        let mut entities = Vec::new();
        for outer in ["Other", "Outer"] {
            let mid = format!("{outer}.Mid");
            let leaf = format!("{mid}.Leaf");
            entities.push(entity(outer, outer, None, EntityKind::Class));
            entities.push(entity("Mid", &mid, Some(outer), EntityKind::Class));
            entities.push(entity("Leaf", &leaf, Some("Mid"), EntityKind::Class));
            entities.push(entity(
                "__init__",
                &format!("{leaf}.__init__"),
                Some("Leaf"),
                EntityKind::Method,
            ));
        }
        entities.push(via_module);
        resolve_reference_intents(&mut entities);

        let caller = entities.last().unwrap();
        let targets: Vec<&str> = caller
            .relationships
            .iter()
            .map(|(uuid, _)| {
                entities
                    .iter()
                    .find(|e| e.uuid == *uuid)
                    .unwrap()
                    .fqn
                    .as_str()
            })
            .collect();
        assert_eq!(targets, ["Outer.Mid.Leaf.__init__"]);
    }

    #[test]
    fn test_receiver_type_paths_are_the_dotted_suffixes_longest_first() {
        let paths = |receiver| receiver_type_paths(receiver).collect::<Vec<_>>();
        assert_eq!(paths("models.Outer.Mid"), ["models.Outer.Mid", "Outer.Mid"]);
        assert_eq!(paths("Outer.Zeta"), ["Outer.Zeta"]);
        assert!(paths("zeta").is_empty());
        assert!(paths("a.b().c").is_empty());
        assert!(paths("xs[0].y").is_empty());
        assert!(paths("a..b").is_empty());
    }

    #[test]
    fn test_function_named_like_class_not_redirected() {
        let foo_function = mock_resolution_entity_with_kind(
            "foo",
            "mod.foo",
            None,
            "test/mod.py",
            EntityKind::Function,
        );

        let mut caller = mock_resolution_entity_with_kind(
            "caller",
            "mod.caller",
            None,
            "test/mod.py",
            EntityKind::Function,
        );
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "foo".to_string(),
            receiver: None,
            line: 5,
            arg_count: None,
        });

        let foo_function_uuid = foo_function.uuid;

        let mut entities = vec![foo_function, caller];
        resolve_reference_intents(&mut entities);

        let caller_entity = entities.iter().find(|e| e.name == "caller").unwrap();
        assert_eq!(caller_entity.relationships.len(), 1);
        assert_eq!(
            caller_entity.relationships[0],
            (foo_function_uuid, RelationshipType::Calls),
            "A function must NOT be redirected — only Class/Struct kinds trigger the redirect"
        );
    }

    // Regression: bug reported on LlamaFactory's webui/chatter.py.
    // `engine.chatter.load_model(args)` was failing to resolve when there were
    // two homonyms in different modules:
    //   - `llamafactory.webui.chatter.WebChatModel.load_model` (method)
    //   - `llamafactory.model.loader.load_model` (top-level function)
    // The receiver chain `engine.chatter` contains the segment `chatter` which
    // uniquely identifies the WebChatModel method via its FQN module path.
    #[test]
    fn test_call_disambiguation_by_receiver_chain_segments() {
        let web_chat_method = mock_resolution_entity_with_kind(
            "load_model",
            "llamafactory.webui.chatter.WebChatModel.load_model",
            Some("WebChatModel"),
            "src/llamafactory/webui/chatter.py",
            EntityKind::Method,
        );
        let loader_fn = mock_resolution_entity_with_kind(
            "load_model",
            "llamafactory.model.loader.load_model",
            None,
            "src/llamafactory/model/loader.py",
            EntityKind::Function,
        );

        let mut caller = mock_resolution_entity_with_kind(
            "build_chat_tab",
            "llamafactory.webui.components.chatbot.build_chat_tab",
            None,
            "src/llamafactory/webui/components/chatbot.py",
            EntityKind::Function,
        );
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "load_model".to_string(),
            receiver: Some("engine.chatter".to_string()),
            line: 42,
            arg_count: Some(1),
        });

        let web_chat_method_uuid = web_chat_method.uuid;
        let loader_fn_uuid = loader_fn.uuid;

        let mut entities = vec![web_chat_method, loader_fn, caller];
        resolve_reference_intents(&mut entities);

        let caller_entity = entities
            .iter()
            .find(|e| e.name == "build_chat_tab")
            .unwrap();
        assert!(
            caller_entity
                .relationships
                .contains(&(web_chat_method_uuid, RelationshipType::Calls)),
            "engine.chatter.load_model(...) must resolve to WebChatModel.load_model"
        );
        assert!(
            !caller_entity
                .relationships
                .iter()
                .any(|(u, _)| *u == loader_fn_uuid),
            "must NOT misattribute to the module-level loader.load_model"
        );
    }

    // Two candidates whose FQNs both contain a single receiver-chain segment
    // (`chatter`) result in a tie and the resolver must NOT pick either one.
    #[test]
    fn test_call_disambiguation_ties_are_dropped() {
        let candidate_a = mock_resolution_entity_with_kind(
            "load_model",
            "mod.chatter.WebChatModel.load_model",
            Some("WebChatModel"),
            "src/a.py",
            EntityKind::Method,
        );
        let candidate_b = mock_resolution_entity_with_kind(
            "load_model",
            "mod.chatter.Other.load_model",
            Some("Other"),
            "src/b.py",
            EntityKind::Method,
        );

        let mut caller = mock_resolution_entity_with_kind(
            "caller",
            "mod.caller",
            None,
            "src/caller.py",
            EntityKind::Function,
        );
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "load_model".to_string(),
            receiver: Some("engine.chatter".to_string()),
            line: 1,
            arg_count: Some(1),
        });

        let candidate_a_uuid = candidate_a.uuid;
        let candidate_b_uuid = candidate_b.uuid;

        let mut entities = vec![candidate_a, candidate_b, caller];
        resolve_reference_intents(&mut entities);

        let caller_entity = entities.iter().find(|e| e.name == "caller").unwrap();
        assert!(
            !caller_entity
                .relationships
                .iter()
                .any(|(u, _)| *u == candidate_a_uuid || *u == candidate_b_uuid),
            "tie on receiver-chain score must drop the call rather than guess"
        );
    }

    // Regression: bug reported on LlamaFactory's webui/chatter.py.
    // `super().__init__()` inside `WebChatModel.__init__` was being resolved to
    // the same-file `WebChatModel.__init__` (the enclosing function itself) via
    // the name_to_uuids fallback, instead of `ChatModel.__init__`.
    #[test]
    fn test_python_super_init_resolves_to_parent_class() {
        let parent_class = mock_resolution_entity_with_kind(
            "ChatModel",
            "llamafactory.chat.ChatModel",
            None,
            "src/llamafactory/chat/chat_model.py",
            EntityKind::PythonClass,
        );
        let parent_init = mock_resolution_entity_with_kind(
            "__init__",
            "llamafactory.chat.ChatModel.__init__",
            Some("ChatModel"),
            "src/llamafactory/chat/chat_model.py",
            EntityKind::Method,
        );
        let mut child_class = mock_resolution_entity_with_kind(
            "WebChatModel",
            "llamafactory.webui.chatter.WebChatModel",
            None,
            "src/llamafactory/webui/chatter.py",
            EntityKind::PythonClass,
        );
        child_class
            .reference_intents
            .push(ReferenceIntent::Extends {
                parent: "ChatModel".to_string(),
                line: 81,
            });

        let mut child_init = mock_resolution_entity_with_kind(
            "__init__",
            "llamafactory.webui.chatter.WebChatModel.__init__",
            Some("WebChatModel"),
            "src/llamafactory/webui/chatter.py",
            EntityKind::Method,
        );
        child_init.reference_intents.push(ReferenceIntent::Call {
            method: "__init__".to_string(),
            receiver: Some("super()".to_string()),
            line: 87,
            arg_count: Some(0),
        });
        child_init.reference_intents.push(ReferenceIntent::Call {
            method: "__init__".to_string(),
            receiver: Some("super()".to_string()),
            line: 93,
            arg_count: Some(1),
        });

        let parent_init_uuid = parent_init.uuid;
        let child_init_uuid = child_init.uuid;

        let mut entities = vec![parent_class, parent_init, child_class, child_init];
        resolve_reference_intents(&mut entities);

        let child_init_entity = entities.iter().find(|e| e.uuid == child_init_uuid).unwrap();

        let calls_to_parent = child_init_entity
            .relationships
            .iter()
            .filter(|(uuid, rel)| *uuid == parent_init_uuid && *rel == RelationshipType::Calls)
            .count();
        assert_eq!(
            calls_to_parent, 1,
            "super().__init__() must resolve to ChatModel.__init__ (deduplicated across the two call sites)"
        );

        let self_calls = child_init_entity
            .relationships
            .iter()
            .filter(|(uuid, rel)| *uuid == child_init_uuid && *rel == RelationshipType::Calls)
            .count();
        assert_eq!(
            self_calls, 0,
            "super().__init__() must NOT be misattributed to the enclosing WebChatModel.__init__"
        );
    }

    // Java/Kotlin style: `super.method()` produces receiver `"super"`.
    #[test]
    fn test_java_super_call_resolves_to_parent_class() {
        let parent_class = mock_resolution_entity_with_kind(
            "Base",
            "com.example.Base",
            None,
            "src/Base.java",
            EntityKind::Class,
        );
        let parent_method = mock_resolution_entity_with_kind(
            "init",
            "com.example.Base.init",
            Some("Base"),
            "src/Base.java",
            EntityKind::Method,
        );
        let mut child_class = mock_resolution_entity_with_kind(
            "Child",
            "com.example.Child",
            None,
            "src/Child.java",
            EntityKind::Class,
        );
        child_class
            .reference_intents
            .push(ReferenceIntent::Extends {
                parent: "Base".to_string(),
                line: 1,
            });

        let mut child_method = mock_resolution_entity_with_kind(
            "init",
            "com.example.Child.init",
            Some("Child"),
            "src/Child.java",
            EntityKind::Method,
        );
        child_method.reference_intents.push(ReferenceIntent::Call {
            method: "init".to_string(),
            receiver: Some("super".to_string()),
            line: 5,
            arg_count: Some(0),
        });

        let parent_method_uuid = parent_method.uuid;
        let child_method_uuid = child_method.uuid;

        let mut entities = vec![parent_class, parent_method, child_class, child_method];
        resolve_reference_intents(&mut entities);

        let child_method_entity = entities
            .iter()
            .find(|e| e.uuid == child_method_uuid)
            .unwrap();
        assert!(
            child_method_entity
                .relationships
                .contains(&(parent_method_uuid, RelationshipType::Calls)),
            "super.init() must resolve to Base.init"
        );
    }

    #[test]
    fn test_python_super_init_no_parent_returns_no_edge() {
        // If the parent class isn't indexed, super().__init__() should drop the
        // call (return None) rather than fall back to the same-file __init__.
        let mut child_class = mock_resolution_entity_with_kind(
            "Orphan",
            "mod.Orphan",
            None,
            "test/mod.py",
            EntityKind::PythonClass,
        );
        child_class
            .reference_intents
            .push(ReferenceIntent::Extends {
                parent: "UnindexedExternal".to_string(),
                line: 1,
            });

        let mut child_init = mock_resolution_entity_with_kind(
            "__init__",
            "mod.Orphan.__init__",
            Some("Orphan"),
            "test/mod.py",
            EntityKind::Method,
        );
        child_init.reference_intents.push(ReferenceIntent::Call {
            method: "__init__".to_string(),
            receiver: Some("super()".to_string()),
            line: 5,
            arg_count: Some(0),
        });

        let child_init_uuid = child_init.uuid;

        let mut entities = vec![child_class, child_init];
        resolve_reference_intents(&mut entities);

        let child_init_entity = entities.iter().find(|e| e.uuid == child_init_uuid).unwrap();
        let self_calls = child_init_entity
            .relationships
            .iter()
            .filter(|(uuid, rel)| *uuid == child_init_uuid && *rel == RelationshipType::Calls)
            .count();
        assert_eq!(
            self_calls, 0,
            "Unresolved super() must not be misattributed to self"
        );
    }

    #[test]
    fn test_python_class_call_with_existing_init_no_duplicate() {
        let foo_class = mock_resolution_entity_with_kind(
            "Foo",
            "mod.Foo",
            None,
            "test/mod.py",
            EntityKind::Class,
        );
        let foo_init = mock_resolution_entity_with_kind(
            "__init__",
            "mod.Foo.__init__",
            Some("Foo"),
            "test/mod.py",
            EntityKind::Method,
        );

        let mut caller = mock_resolution_entity_with_kind(
            "caller",
            "mod.caller",
            None,
            "test/mod.py",
            EntityKind::Function,
        );
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "Foo".to_string(),
            receiver: None,
            line: 10,
            arg_count: None,
        });
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "__init__".to_string(),
            receiver: Some("Foo".to_string()),
            line: 10,
            arg_count: None,
        });

        let foo_init_uuid = foo_init.uuid;

        let mut entities = vec![foo_class, foo_init, caller];
        resolve_reference_intents(&mut entities);

        let caller_entity = entities.iter().find(|e| e.name == "caller").unwrap();
        let init_calls = caller_entity
            .relationships
            .iter()
            .filter(|(uuid, rel)| *uuid == foo_init_uuid && *rel == RelationshipType::Calls)
            .count();
        assert_eq!(
            init_calls, 1,
            "There must be exactly one Calls edge to Foo.__init__ (parser + redirect deduplicated)"
        );
    }

    #[test]
    fn test_type_receiver_prefers_exact_class_over_suffix_homonym() {
        let http_impl = mock_resolution_entity_at(
            "fetchItems",
            "com.a.impl.HttpCatalogProvider.fetchItems",
            Some("HttpCatalogProvider"),
            "src/impl/HttpCatalogProvider.java",
        );
        let iface = mock_resolution_entity_at(
            "fetchItems",
            "com.z.api.CatalogProvider.fetchItems",
            Some("CatalogProvider"),
            "src/api/CatalogProvider.java",
        );
        let mut caller = mock_resolution_entity_at(
            "build",
            "com.web.ReportService.build",
            Some("ReportService"),
            "src/web/ReportService.java",
        );
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "fetchItems".to_string(),
            receiver: Some("CatalogProvider".to_string()),
            line: 10,
            arg_count: None,
        });

        let iface_uuid = iface.uuid;
        let mut entities = vec![http_impl, iface, caller];
        resolve_reference_intents(&mut entities);

        let caller_entity = entities.iter().find(|e| e.name == "build").unwrap();
        assert_eq!(caller_entity.relationships.len(), 1);
        assert_eq!(
            caller_entity.relationships[0],
            (iface_uuid, RelationshipType::Calls),
            "Expected call to resolve to CatalogProvider.fetchItems, not HttpCatalogProvider.fetchItems"
        );
    }

    #[test]
    fn test_contains_on_segment_boundary() {
        let needle = "LookupService.listOptions";
        assert!(contains_on_segment_boundary(
            "com.x.LookupService.listOptions",
            needle
        ));
        assert!(contains_on_segment_boundary(
            "LookupService.listOptions",
            needle
        ));
        assert!(contains_on_segment_boundary(
            "crate::LookupService.listOptions",
            needle
        ));
        assert!(contains_on_segment_boundary(
            "pkg.LookupService.listOptions.<anonymous@3>.run",
            needle
        ));
        assert!(!contains_on_segment_boundary(
            "com.x.DefaultLookupService.listOptions",
            needle
        ));
        assert!(!contains_on_segment_boundary(
            "com.x.LookupService.listOptionsAsync",
            needle
        ));
        // A later whole-segment occurrence still counts.
        assert!(contains_on_segment_boundary(
            "a.DefaultLookupService.listOptions.LookupService.listOptions",
            needle
        ));
    }

    /// Mock a `Call` intent from `LookupController.options` through an
    /// untyped receiver (e.g. a field inherited from another file).
    fn lookup_caller(receiver: &str) -> ResolutionEntity {
        let mut caller = mock_resolution_entity_at(
            "options",
            "com.web.LookupController.options",
            Some("LookupController"),
            "src/web/LookupController.java",
        );
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "listOptions".to_string(),
            receiver: Some(receiver.to_string()),
            line: 12,
            arg_count: None,
        });
        caller
    }

    fn lookup_method(class: &str) -> ResolutionEntity {
        mock_resolution_entity_at(
            "listOptions",
            &format!("com.service.{class}.listOptions"),
            Some(class),
            &format!("src/service/{class}.java"),
        )
    }

    #[test]
    fn test_untyped_receiver_never_binds_to_implementation_containing_interface_name() {
        // Issue #29: `DefaultLookupService` sorts before `LookupService`, so a
        // plain substring match on `LookupService.listOptions` picked the
        // implementation.
        let iface = lookup_method("LookupService");
        let implementation = lookup_method("DefaultLookupService");
        let iface_uuid = iface.uuid;
        let mut entities = vec![implementation, iface, lookup_caller("lookupService")];
        resolve_reference_intents(&mut entities);

        let caller = entities.iter().find(|e| e.name == "options").unwrap();
        assert_eq!(
            caller.relationships,
            vec![(iface_uuid, RelationshipType::Calls)],
            "lookupService.listOptions() must bind to LookupService.listOptions"
        );
    }

    #[test]
    fn test_untyped_receiver_with_this_prefix_binds_to_interface() {
        let iface = lookup_method("LookupService");
        let implementation = lookup_method("DefaultLookupService");
        let iface_uuid = iface.uuid;
        let mut entities = vec![implementation, iface, lookup_caller("this.lookupService")];
        resolve_reference_intents(&mut entities);

        let caller = entities.iter().find(|e| e.name == "options").unwrap();
        assert_eq!(
            caller.relationships,
            vec![(iface_uuid, RelationshipType::Calls)]
        );
    }

    #[test]
    fn test_untyped_receiver_keeps_unique_implementation_as_fallback() {
        // Without the interface in scope the only candidate still wins
        // through the homonym fallback: tightening the match costs no recall.
        let implementation = lookup_method("DefaultLookupService");
        let impl_uuid = implementation.uuid;
        let mut entities = vec![implementation, lookup_caller("lookupService")];
        resolve_reference_intents(&mut entities);

        let caller = entities.iter().find(|e| e.name == "options").unwrap();
        assert_eq!(
            caller.relationships,
            vec![(impl_uuid, RelationshipType::Calls)]
        );
    }

    #[test]
    fn test_untyped_receiver_ignores_method_name_prefix() {
        let mut async_variant = mock_resolution_entity_at(
            "listOptionsAsync",
            "com.service.LookupService.listOptionsAsync",
            Some("LookupService"),
            "src/service/LookupService.java",
        );
        async_variant.name = "listOptionsAsync".to_string();
        let mut entities = vec![async_variant, lookup_caller("lookupService")];
        resolve_reference_intents(&mut entities);

        let caller = entities.iter().find(|e| e.name == "options").unwrap();
        assert!(
            caller.relationships.is_empty(),
            "listOptions() must not bind to listOptionsAsync: {:?}",
            caller.relationships
        );
    }

    #[test]
    fn test_type_receiver_resolves_inherited_interface_method() {
        let base_method = mock_resolution_entity_at(
            "fetchItems",
            "com.api.BaseProvider.fetchItems",
            Some("BaseProvider"),
            "src/api/BaseProvider.java",
        );
        let other_method = mock_resolution_entity_at(
            "fetchItems",
            "com.api.OtherProvider.fetchItems",
            Some("OtherProvider"),
            "src/api/OtherProvider.java",
        );
        let mut child_iface = mock_resolution_entity_with_kind(
            "CatalogProvider",
            "com.api.CatalogProvider",
            None,
            "src/api/CatalogProvider.java",
            EntityKind::Interface,
        );
        child_iface
            .reference_intents
            .push(ReferenceIntent::Extends {
                parent: "BaseProvider".to_string(),
                line: 3,
            });
        let mut caller = mock_resolution_entity_at(
            "build",
            "com.web.ReportService.build",
            Some("ReportService"),
            "src/web/ReportService.java",
        );
        caller.reference_intents.push(ReferenceIntent::Call {
            method: "fetchItems".to_string(),
            receiver: Some("CatalogProvider".to_string()),
            line: 10,
            arg_count: None,
        });

        let base_method_uuid = base_method.uuid;
        let mut entities = vec![base_method, other_method, child_iface, caller];
        resolve_reference_intents(&mut entities);

        let caller_entity = entities.iter().find(|e| e.name == "build").unwrap();
        assert_eq!(caller_entity.relationships.len(), 1);
        assert_eq!(
            caller_entity.relationships[0],
            (base_method_uuid, RelationshipType::Calls),
            "Expected call to resolve to BaseProvider.fetchItems via extends hierarchy"
        );
    }

    /// A type `name` declared in `<name>.<ext>`, extending `parent`.
    fn type_in(name: &str, parent: Option<&str>, ext: &str, kind: EntityKind) -> ResolutionEntity {
        let mut class =
            mock_resolution_entity_with_kind(name, name, None, &format!("src/{name}.{ext}"), kind);
        if let Some(parent) = parent {
            class.reference_intents.push(ReferenceIntent::Extends {
                parent: parent.to_string(),
                line: 1,
            });
        }
        class
    }

    /// The method `<class>.<name>` declared in `<class>.<ext>`.
    fn method_in(class: &str, name: &str, ext: &str) -> ResolutionEntity {
        mock_resolution_entity_at(
            name,
            &format!("{class}.{name}"),
            Some(class),
            &format!("src/{class}.{ext}"),
        )
    }

    fn bare_call(method: &str) -> ReferenceIntent {
        ReferenceIntent::Call {
            method: method.to_string(),
            receiver: None,
            line: 1,
            arg_count: Some(0),
        }
    }

    /// The FQNs `caller` (the first entity) calls once `entities` are
    /// resolved.
    fn called_fqns(mut entities: Vec<ResolutionEntity>) -> Vec<String> {
        resolve_reference_intents(&mut entities);
        let mut fqns: Vec<String> = entities[0]
            .relationships
            .iter()
            .filter(|(_, rel)| *rel == RelationshipType::Calls)
            .filter_map(|(uuid, _)| entities.iter().find(|e| e.uuid == *uuid))
            .map(|e| e.fqn.clone())
            .collect();
        fqns.sort();
        fqns
    }

    /// Issue #101: where `this` is implicit (C#, Java, Kotlin, Groovy), a
    /// bare call to an inherited method binds through the enclosing type's
    /// hierarchy, as `this.M()` does, and never to a same-named method of
    /// an unrelated type. In TypeScript a bare call is a function call.
    #[test]
    fn test_bare_call_walks_supertypes_where_this_is_implicit() {
        let hierarchy = |ext: &str, kind: EntityKind| {
            let mut head = method_in("CdpPage", "Head", ext);
            head.reference_intents = vec![bare_call("Title")];
            vec![
                head,
                type_in("CdpPage", Some("MidPage"), ext, kind.clone()),
                type_in("MidPage", Some("Page"), ext, kind.clone()),
                type_in("Page", None, ext, kind.clone()),
                type_in("Frame", None, ext, kind),
                method_in("Page", "Title", ext),
                method_in("Frame", "Title", ext),
            ]
        };
        for ext in ["cs", "java", "kt", "groovy"] {
            assert_eq!(
                called_fqns(hierarchy(ext, EntityKind::CSharpClass)),
                ["Page.Title"],
                "{ext}"
            );
        }
        assert!(called_fqns(hierarchy("ts", EntityKind::Class)).is_empty());
        assert!(has_implicit_this("src/A.cs") && !has_implicit_this("src/a.rs"));
    }

    /// Issue #104: `base.M()` and `this.M()` start at the enclosing type's
    /// FQN when the hierarchy knows it, so a nested `Outer.Worker` walks its
    /// own base class and not the one of a same-named type elsewhere.
    #[test]
    fn test_super_and_this_start_at_the_enclosing_type_fqn() {
        let class = |fqn: &str, parent: &str| {
            let name = fqn.rsplit('.').next().unwrap();
            let mut class = mock_resolution_entity_with_kind(
                name,
                fqn,
                None,
                "src/Jobs.cs",
                EntityKind::CSharpClass,
            );
            class.reference_intents.push(ReferenceIntent::Extends {
                parent: parent.to_string(),
                line: 1,
            });
            class
        };
        let method = |class_fqn: &str, name: &str| {
            let class = class_fqn.rsplit('.').next().unwrap();
            let mut method = mock_resolution_entity_at(
                name,
                &format!("{class_fqn}.{name}"),
                Some(class),
                "src/Jobs.cs",
            );
            method.enclosing_class_fqn = Some(class_fqn.to_string());
            method
        };
        let mut execute = method("Qa.Outer.Worker", "Execute");
        execute.reference_intents =
            vec![receiver_call("Run", "super"), receiver_call("Log", "this")];
        let entities = vec![
            execute,
            class("Qa.Outer.Worker", "WorkerBase"),
            // Another `Worker`, whose base declares the same methods.
            class("Qa.Other.Worker", "OtherBase"),
            method("Qa.WorkerBase", "Run"),
            method("Qa.WorkerBase", "Log"),
            method("Qa.OtherBase", "Run"),
            method("Qa.OtherBase", "Log"),
        ];
        assert_eq!(
            called_fqns(entities),
            ["Qa.WorkerBase.Log", "Qa.WorkerBase.Run"]
        );
    }

    /// Issue #118: two packages each declare `Base`, `Mid extends Base` and
    /// `Page extends Mid`; `Page.head()`'s `title()` and `this.title()` bind
    /// to the `Base.title` of its own package, in Java and Groovy (whose
    /// members record no enclosing-type FQN) as in C#, whichever package
    /// comes first.
    #[test]
    fn test_inherited_call_binds_in_the_callers_package() {
        let declarations = |package: &str, ext: &str| {
            let class = |name: &str, parent: Option<&str>| {
                let mut class = type_in(name, parent, ext, EntityKind::Class);
                class.fqn = format!("{package}.{name}");
                class.file_path = format!("{package}/{name}.{ext}");
                class
            };
            let method = |class: &str, name: &str| {
                mock_resolution_entity_at(
                    name,
                    &format!("{package}.{class}.{name}"),
                    Some(class),
                    &format!("{package}/{class}.{ext}"),
                )
            };
            let mut head = method("Page", "head");
            head.reference_intents = vec![bare_call("title"), receiver_call("title", "this")];
            vec![
                head,
                class("Page", Some("Mid")),
                class("Mid", Some("Base")),
                class("Base", None),
                method("Base", "title"),
            ]
        };
        for ext in ["java", "groovy", "cs"] {
            for (own, other) in [("qa.one", "qa.two"), ("qa.two", "qa.one")] {
                let mut entities = declarations(own, ext);
                entities.extend(declarations(other, ext));
                assert_eq!(
                    called_fqns(entities),
                    [format!("{own}.Base.title")],
                    "{ext}, caller in {own}"
                );
            }
        }
    }

    /// Issue #106: instantiating a class with no `__init__` of its own
    /// reaches the nearest inherited one, however many levels up, and so
    /// does `super().__init__()`.
    #[test]
    fn test_python_init_is_found_through_the_whole_hierarchy() {
        let class = |name: &str, parent: Option<&str>| {
            let mut class = type_in(name, parent, "py", EntityKind::PythonClass);
            class.fqn = format!("base.{name}");
            class.file_path = "base.py".to_string();
            class
        };
        let init = |class: &str| {
            mock_resolution_entity_at(
                "__init__",
                &format!("base.{class}.__init__"),
                Some(class),
                "base.py",
            )
        };
        let hierarchy = || {
            vec![
                class("Base", None),
                class("Middle", Some("Base")),
                class("Leaf", Some("Middle")),
                class("Custom", Some("Middle")),
                init("Base"),
            ]
        };

        let mut make_leaf = mock_resolution_entity_with_kind(
            "make_leaf",
            "base.make_leaf",
            None,
            "base.py",
            EntityKind::Function,
        );
        make_leaf.reference_intents = vec![ReferenceIntent::Call {
            method: "Leaf".to_string(),
            receiver: None,
            line: 9,
            arg_count: Some(1),
        }];
        let mut entities = vec![make_leaf];
        entities.extend(hierarchy());
        assert_eq!(called_fqns(entities), ["base.Base.__init__"]);

        let mut custom_init = init("Custom");
        custom_init.reference_intents = vec![receiver_call("__init__", "super()")];
        let mut entities = vec![custom_init];
        entities.extend(hierarchy());
        assert_eq!(called_fqns(entities), ["base.Base.__init__"]);
    }

    /// Issue #103: a class outside the batch (its file unchanged in an
    /// incremental run) is still redirected to its `__init__`: its kind
    /// and name are read from the graph.
    #[test]
    fn test_python_class_call_outside_the_batch_redirects_to_init() {
        use crate::pipeline::ingest::resolve::resolve_reference_intents_with_mappings;

        let mut build_engine = mock_resolution_entity_with_kind(
            "build_engine",
            "app.build_engine",
            None,
            "app.py",
            EntityKind::Function,
        );
        build_engine.reference_intents = vec![
            ReferenceIntent::Call {
                method: "Engine".to_string(),
                receiver: None,
                line: 5,
                arg_count: Some(1),
            },
            ReferenceIntent::Call {
                method: "Turbo".to_string(),
                receiver: None,
                line: 6,
                arg_count: Some(1),
            },
        ];
        let (mut mappings, uuids) = stored_mappings(&[
            ("Engine", "pkg.models.Engine", EntityKind::PythonClass),
            (
                "__init__",
                "pkg.models.Engine.__init__",
                EntityKind::PythonMethod,
            ),
            ("Turbo", "pkg.models.Turbo", EntityKind::PythonClass),
        ]);
        mappings
            .extends_map
            .insert("Turbo".to_string(), vec!["pkg.models.Engine".to_string()]);

        let mut entities = vec![build_engine];
        resolve_reference_intents_with_mappings(&mut entities, mappings);

        // Both calls reach the one `__init__`, deduplicated.
        assert_eq!(
            entities[0].relationships,
            vec![(uuids[1], RelationshipType::Calls)]
        );
    }

    /// A C++ method `Motor::probe` with the parameter list `params`.
    fn probe_overload(params: &str) -> ResolutionEntity {
        let mut entity =
            mock_resolution_entity_at("probe", "Motor::probe", Some("Motor"), "motor.hpp");
        entity.signature = Some(format!("probe{params}"));
        entity
    }

    fn probe_call(arg_count: usize) -> ResolutionEntity {
        let mut caller = mock_resolution_entity_at("one_arg", "one_arg", None, "main.cpp");
        caller.reference_intents = vec![ReferenceIntent::Call {
            method: "probe".to_string(),
            receiver: Some("m".to_string()),
            line: 2,
            arg_count: Some(arg_count),
        }];
        caller
    }

    /// Issue #112: the overloads of one method are one declaration, so a
    /// call from another file on a receiver of unknown type binds to the
    /// overload of its arity; with a same-named method of another type the
    /// name stays ambiguous.
    #[test]
    fn test_overloads_in_another_file_are_one_declaration() {
        for arity in [1usize, 2] {
            let (one, two) = (probe_overload("(int a)"), probe_overload("(int a, int b)"));
            let expected = if arity == 1 { one.uuid } else { two.uuid };
            let mut entities = vec![probe_call(arity), two, one];
            resolve_reference_intents(&mut entities);
            assert_eq!(
                entities[0].relationships,
                vec![(expected, RelationshipType::Calls)],
                "arity {arity}"
            );
        }

        // No overload takes three arguments.
        let mut entities = vec![
            probe_call(3),
            probe_overload("(int a)"),
            probe_overload("(int a, int b)"),
        ];
        resolve_reference_intents(&mut entities);
        assert!(entities[0].relationships.is_empty());

        // A `probe` of another type: two declarations, no evidence.
        let mut other = mock_resolution_entity_at("probe", "Pump::probe", Some("Pump"), "pump.hpp");
        other.signature = Some("probe(int a)".to_string());
        let mut entities = vec![probe_call(1), probe_overload("(int a)"), other];
        resolve_reference_intents(&mut entities);
        assert!(entities[0].relationships.is_empty());
    }

    /// Issue #112: the overloads read from the graph (their header
    /// unchanged in an incremental run) are told apart by arity as those of
    /// the batch are.
    #[test]
    fn test_overloads_outside_the_batch_are_told_apart_by_arity() {
        use crate::db::graph::StoredEntity;
        use crate::pipeline::ingest::resolve::resolve_reference_intents_with_mappings;

        for arity in [1usize, 2] {
            let (mut mappings, uuids) = stored_mappings(&[
                ("probe", "Motor::probe", EntityKind::CppMethod),
                ("probe", "Motor::probe", EntityKind::CppMethod),
            ]);
            for (uuid, params) in uuids.iter().zip(["(int a)", "(int a, int b)"]) {
                mappings.local_entities.insert(
                    *uuid,
                    StoredEntity {
                        name: "probe".to_string(),
                        fqn: "Motor::probe".to_string(),
                        file_path: "motor.hpp".to_string(),
                        start_line: 1,
                        signature: Some(format!("probe{params}")),
                        ..StoredEntity::default()
                    },
                );
            }
            let mut entities = vec![probe_call(arity)];
            resolve_reference_intents_with_mappings(&mut entities, mappings);
            assert_eq!(
                entities[0].relationships,
                vec![(uuids[arity - 1], RelationshipType::Calls)],
                "arity {arity}"
            );
        }
    }

    /// Issue #205: a call binds to what its own language can call, and a
    /// homonym in another one hides nothing.
    #[test]
    fn a_call_stays_within_its_language() {
        let call = |file: &str, receiver: Option<&str>, method: &str| {
            let mut caller = mock_resolution_entity_with_kind(
                "caller",
                "caller",
                None,
                file,
                EntityKind::Function,
            );
            caller.reference_intents.push(ReferenceIntent::Call {
                method: method.to_string(),
                receiver: receiver.map(str::to_string),
                line: 1,
                arg_count: None,
            });
            caller
        };
        let declared = |file: &str, fqn: &str| {
            let name = fqn.rsplit(['.', ':']).next().unwrap_or(fqn);
            mock_resolution_entity_with_kind(name, fqn, None, file, EntityKind::Method)
        };
        let bound = |caller: ResolutionEntity, targets: &[(&str, &str)]| {
            let mut entities = vec![caller];
            entities.extend(targets.iter().map(|(file, fqn)| declared(file, fqn)));
            resolve_reference_intents(&mut entities);
            let targets: Vec<Uuid> = entities[0].relationships.iter().map(|r| r.0).collect();
            let files = entities.iter().filter(|e| targets.contains(&e.uuid));
            files.map(|e| e.file_path.clone()).collect::<Vec<_>>()
        };
        let none: [&str; 0] = [];
        for (file, receiver, method) in [
            ("tool.py", None, "len"),
            ("tool.py", Some("found"), "len"),
            ("tool.py", Some("pcm"), "len"),
            ("tool.cpp", None, "len"),
            ("tool.java", Some("pcm"), "len"),
        ] {
            let caller = call(file, receiver, method);
            assert_eq!(bound(caller, &[("pcm.rs", "qa::Pcm::len")]), none, "{file}");
        }
        // The document `docs/lib.frame.page.md`.
        let document = [("docs/lib.frame.page.md", "lib.frame.page")];
        assert_eq!(bound(call("a.ts", Some("frame"), "page"), &document), none);

        let homonyms = [("lib.rs", "helper"), ("b.py", "helper"), ("b.c", "helper")];
        for (caller, target) in [("a.py", "b.py"), ("a.rs", "lib.rs"), ("a.cpp", "b.c")] {
            assert_eq!(bound(call(caller, None, "helper"), &homonyms), [target]);
        }
        let types = [("p.rs", "qa::Pcm::len"), ("P.java", "a.Pcm.len")];
        assert_eq!(bound(call("A.kt", Some("pcm"), "len"), &types), ["P.java"]);
    }

    /// Issue #205: Rust and C call each other's functions by the names an
    /// `extern` block declares or `#[no_mangle]` exports, and no other.
    #[test]
    fn rust_and_c_call_each_other_by_their_ffi_names() {
        let function = |name: &str, file: &str, called: &str| {
            let mut entity =
                mock_resolution_entity_with_kind(name, name, None, file, EntityKind::RustFunction);
            entity.reference_intents.push(ReferenceIntent::Call {
                method: called.to_string(),
                receiver: None,
                line: 1,
                arg_count: None,
            });
            entity
        };
        let mut entities = vec![
            function("rust_run", "src/lib.rs", "c_add"),
            function("rust_other", "src/lib.rs", "c_hidden"),
            function("rs_add", "src/lib.rs", "missing"),
            function("c_run", "c/add.c", "rs_add"),
            function("c_other", "c/add.c", "rust_run"),
            function("c_add", "c/add.c", "missing"),
            function("c_hidden", "c/add.c", "missing"),
        ];
        entities[0].rust_file.ffi_names = vec!["c rs_add=rs_add".to_string(), "c_add".to_string()];
        // `extern "C" fn rs_add` needs no `pub`.
        entities[2].internal_linkage = true;
        resolve_reference_intents(&mut entities);
        let calls = |uuid: Uuid| vec![(uuid, RelationshipType::Calls)];
        assert_eq!(entities[0].relationships, calls(entities[5].uuid));
        assert_eq!(entities[1].relationships, vec![]);
        assert_eq!(entities[3].relationships, calls(entities[2].uuid));
        assert_eq!(entities[4].relationships, vec![]);
    }

    /// Issue #206: a Rust function without `pub` is called only from its
    /// module and those below it, or from a file its `#[path]` names.
    #[test]
    fn a_private_rust_method_is_called_from_its_module() {
        for (file, is_caller) in [
            ("src/rebind.rs", true),
            ("src/rebind/mentions.rs", true),
            ("src/rebind_tests.rs", true),
            ("src/other/rebind_tests.rs", false),
            ("src/runner.rs", false),
        ] {
            let mut is_empty = mock_resolution_entity_with_kind(
                "is_empty",
                "qa::rebind::Changed::is_empty",
                Some("Changed"),
                "src/rebind.rs",
                EntityKind::RustMethod,
            );
            is_empty.internal_linkage = true;
            is_empty.included_sources = vec!["src/rebind_tests.rs".to_string()];
            let mut caller = mock_resolution_entity_with_kind(
                "caller",
                "qa::caller",
                None,
                file,
                EntityKind::RustFunction,
            );
            caller.reference_intents.push(ReferenceIntent::Call {
                method: "is_empty".to_string(),
                receiver: Some("names".to_string()),
                line: 1,
                arg_count: None,
            });
            let expected = is_caller.then_some((is_empty.uuid, RelationshipType::Calls));
            let mut entities = vec![is_empty, caller];
            resolve_reference_intents(&mut entities);
            let found = entities[1].relationships.first().copied();
            assert_eq!(found, expected, "{file}");
        }
    }

    /// Issue #206: what a Rust call may name by its name alone.
    #[test]
    fn a_rust_name_alone_binds_to_what_it_can_call() {
        let build = ("build", "qa::fqn::Segments::build", EntityKind::RustMethod);
        let module = ("scope", "qa::java::scope", EntityKind::RustModule);
        let scope = ("scope", "qa::run::scope", EntityKind::RustFunction);
        let public = ("collect", "qa::pool::Pool::collect", EntityKind::RustMethod);
        let private = ("collect", "qa::list::List::collect", EntityKind::RustMethod);
        let function = ("collect", "qa::list::collect", EntityKind::RustFunction);
        let open = ("open", "qa::pool::Pool::open", EntityKind::RustMethod);
        let opens = ("open", "qa::ring::Ring::open", EntityKind::RustMethod);
        let summary = ("summary", "qa::view::View::summary", EntityKind::RustMethod);
        let summarize = ("summary", "qa::list::summary", EntityKind::RustFunction);
        for (receiver, method, targets, expected) in [
            // `build()` is a function, `x.build()` a method.
            (None, "build", vec![build.clone()], None),
            (Some("x"), "build", vec![build], Some(0)),
            (None, "scope", vec![module.clone()], None),
            (None, "scope", vec![module, scope.clone()], Some(1)),
            (Some("std::thread::"), "scope", vec![scope.clone()], None),
            (Some("qa::"), "scope", vec![scope], Some(0)),
            // Two types declare it, though one is private.
            (Some("x"), "collect", vec![public.clone()], Some(0)),
            (Some("x"), "collect", vec![public.clone(), private], None),
            // `x.open()` is not `Pool::open(path)`, which it does not hide.
            (Some("x"), "open", vec![open.clone()], None),
            (Some("Pool"), "open", vec![open.clone()], Some(0)),
            (Some("x"), "open", vec![opens, open], Some(0)),
            // It never is a function.
            (Some("x"), "summary", vec![summary, summarize], Some(0)),
            // But `x` may well be an iterator.
            (Some("x"), "collect", vec![public, function], None),
        ] {
            let mut entities: Vec<ResolutionEntity> = targets
                .into_iter()
                .map(|(name, fqn, kind)| {
                    let file = format!("src/{}.rs", fqn.split("::").nth(1).unwrap_or(""));
                    mock_resolution_entity_with_kind(name, fqn, None, &file, kind)
                })
                .collect();
            for entity in &mut entities {
                entity.internal_linkage = entity.file_path == "src/list.rs";
                let takes_no_self = entity.fqn == "qa::pool::Pool::open";
                let signature = if takes_no_self {
                    "(path: &Path)"
                } else {
                    "(&self)"
                };
                entity.signature = Some(signature.to_string());
            }
            let mut caller = mock_resolution_entity_with_kind(
                "caller",
                "qa::app::caller",
                None,
                "src/app.rs",
                EntityKind::RustFunction,
            );
            caller.reference_intents.push(ReferenceIntent::Call {
                method: method.to_string(),
                receiver: receiver.map(str::to_string),
                line: 1,
                arg_count: None,
            });
            let expected: Vec<_> = expected
                .map(|target: usize| (entities[target].uuid, RelationshipType::Calls))
                .into_iter()
                .collect();
            entities.push(caller);
            resolve_reference_intents(&mut entities);
            let found = &entities[entities.len() - 1].relationships;
            assert_eq!(found, &expected, "{receiver:?} {method}");
        }
    }
}
