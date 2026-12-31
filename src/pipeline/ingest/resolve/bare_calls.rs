//! The target of a call made on nothing (`open()`), in every language but
//! Rust, C and C++: what the scopes around it declare as that name.

use uuid::Uuid;

use super::calls::{
    CallerScope, Language, disambiguate_overload, resolve_homonym_fallback,
    resolve_implicit_this_call, resolve_in_type_hierarchy,
};
use super::context::ResolutionContext;
use super::modules::{Denoted, Used};
use super::named_types::{
    NamedType, enclosing_types, imported_member, is_type_identifier, named_type, seen_type,
    static_usings, type_of_fqn,
};
use super::projects::SeenType;
use super::receivers::{is_method, owner_of};
use super::standard_methods::is_standard;
use crate::models::{CallIntent, EntityKind, ImportScope, LanguageFamily};

/// The function, the method or the class `intent` calls by its name alone.
pub(super) fn resolve_bare_call(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let scope = ctx.import_scopes.get(caller.file_path);
    match (caller.language, scope) {
        (Language::JavaScript, None) => in_module(intent, caller, &ImportScope::default(), ctx),
        (Language::JavaScript | Language::Python, Some(scope)) => {
            in_module(intent, caller, scope, ctx)
        }
        (Language::Java | Language::Kotlin | Language::Groovy | Language::CSharp, Some(scope)) => {
            // Groovy and C# write `new`.
            let is_creation = matches!(caller.language, Language::Java | Language::Kotlin)
                && is_type_identifier(&intent.method);
            if is_creation {
                match named_type(&intent.method, caller, ctx) {
                    Some(NamedType::Indexed(class)) => return created(class, intent, ctx),
                    Some(NamedType::External) if caller.language == Language::Java => return None,
                    _ => {}
                }
            }
            local_function(intent, caller, ctx)
                .or_else(|| of_enclosing_types(intent, caller, ctx))
                .or_else(|| of_static_import(intent, caller, scope, ctx))
                .or_else(|| match caller.language {
                    Language::Kotlin => kotlin_function(intent, caller, scope, ctx),
                    Language::Groovy => script_function(intent, caller, ctx)
                        .or_else(|| kotlin_function(intent, caller, scope, ctx)),
                    Language::CSharp => function_of_program(intent, caller, ctx),
                    _ => None,
                })
        }
        _ => {
            if caller.language != Language::Python
                && let Some(uuid) = resolve_implicit_this_call(intent, caller, ctx)
            {
                return Some(uuid);
            }
            by_name(intent, caller, ctx)
        }
    }
}

/// A call in a JavaScript, TypeScript or Python file, which sees what it
/// declares and what it imports: never a method, whose object is always
/// written.
fn in_module(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    scope: &ImportScope,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let index = ctx.modules;
    let (file, used) = (caller.file_path, Used::Called);
    let denoted = index.denoted(&intent.method, caller, scope, used).denoted;
    let name = caller.as_declared(&intent.method);
    let target = match denoted {
        Denoted::Declared(uuid) => Some(uuid),
        Denoted::Module(modules) => index.default_export(&modules, name, used),
        // The module it is imported from is unknown.
        Denoted::Unknown => {
            let functions = functions_named(name, file, ctx);
            resolve_homonym_fallback(&functions, intent.arg_count, None, file, ctx)
        }
        // One of a dependency repository, or that Rust exports.
        Denoted::Foreign | Denoted::Missing(_) | Denoted::Undeclared => {
            let functions = functions_named(name, file, ctx).into_iter();
            let mut functions = functions.filter(|uuid| ctx.is_of_library(uuid, file));
            functions.next().filter(|_| functions.next().is_none())
        }
    }?;
    // A variable may hold a function or a class a call made
    // (`const useStore = create(…)`, `User = get_user_model()`).
    Some(disambiguate_overload(target, intent, ctx))
}

/// The functions and classes named `name` that are no members.
fn functions_named(name: &str, caller_file: &str, ctx: &ResolutionContext<'_>) -> Vec<Uuid> {
    let named = ctx.name_to_uuids.get(name).map_or(&[][..], Vec::as_slice);
    let mut functions = ctx.callable_from(named, caller_file).into_owned();
    functions.retain(|uuid| {
        let is_member = matches!(
            ctx.kind_of(uuid),
            Some(EntityKind::Method | EntityKind::PythonMethod | EntityKind::Constant)
        );
        // The FQN of a function of these languages is its name.
        !is_member && (ctx.is_of_library(uuid, caller_file) || owner_of(uuid, ctx).is_none())
    });
    functions
}

/// The class `seen`, or the constructor of it taking the arguments of `intent`
/// where the constructors are entities (C#). A function may have the FQN of a
/// type (Kotlin).
fn created(seen: SeenType<'_>, intent: &CallIntent, ctx: &ResolutionContext<'_>) -> Option<Uuid> {
    let SeenType { fqn, from: file } = seen;
    let first = ctx.declared_as(fqn, file).next()?;
    let is_type = |uuid: &Uuid| ctx.kind_of(uuid).is_some_and(EntityKind::is_type_like);
    let functions: Vec<Uuid> = ctx
        .declared_as(fqn, file)
        .filter(|uuid| !is_type(uuid) && has_arity(uuid, intent, ctx))
        .collect();
    match (type_of_fqn(fqn, file, ctx), functions.first()) {
        (Some(class), _) => Some(constructor_of(class, seen, intent, ctx).unwrap_or(class)),
        (None, function) => Some(*function.unwrap_or(&first)),
    }
}

/// Whether the arity `uuid` declares, if it does, is that of the call.
fn has_arity(uuid: &Uuid, intent: &CallIntent, ctx: &ResolutionContext<'_>) -> bool {
    let declared = ctx.uuid_to_arg_count.and_then(|all| all.get(uuid));
    match (intent.arg_count, declared) {
        (Some(call), Some(&declared)) => call == declared,
        _ => true,
    }
}

/// The constructor of the class `seen` taking the arguments of `intent`.
fn constructor_of(
    class: Uuid,
    seen: SeenType<'_>,
    intent: &CallIntent,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    intent.arg_count?;
    let name = seen.fqn.rsplit('.').next()?;
    let is_constructor =
        |uuid: &Uuid| *uuid != class && ctx.kind_of(uuid) == Some(&EntityKind::CSharpConstructor);
    ctx.declared_as(&format!("{}.{name}", seen.fqn), seen.from)
        .filter(is_constructor)
        .find(|uuid| has_arity(uuid, intent, ctx))
}

/// `new Repo(…)` in C#, where a method may be named like a type: `qualifier`
/// is what the name is written after (`Qa.Data`).
pub(super) fn resolve_creation(
    intent: &CallIntent,
    qualifier: &str,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let path = if qualifier.is_empty() {
        intent.method.clone()
    } else {
        format!("{qualifier}.{}", intent.method)
    };
    match named_type(&path, caller, ctx) {
        Some(NamedType::Indexed(class)) => created(class, intent, ctx),
        Some(_) => None,
        None => by_name(intent, caller, ctx),
    }
}

/// `[Audited]` in C#: the type of that name, or the one with the suffix an
/// attribute may leave out.
pub(super) fn resolve_attribute(
    intent: &CallIntent,
    qualifier: &str,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    resolve_creation(intent, qualifier, caller, ctx).or_else(|| {
        let suffixed = CallIntent {
            method: format!("{}Attribute", intent.method),
            ..intent.clone()
        };
        resolve_creation(&suffixed, qualifier, caller, ctx)
    })
}

/// A method of the type around the call or of one of its supertypes, or else
/// of the type around that one. In a function extending a type, one of that
/// type first.
fn of_enclosing_types(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let extended = caller
        .extended_type
        .and_then(|name| match named_type(name, caller, ctx)? {
            NamedType::Indexed(class) => Some(class),
            _ => None,
        });
    let member = |class| resolve_in_type_hierarchy(class, intent, ctx);
    extended
        .and_then(member)
        .or_else(|| enclosing_types(caller, ctx).find_map(member))
}

/// A static member a Java or Groovy file imports, or a C# one uses. The import
/// names its type in full: one whose path only ends alike is another.
fn of_static_import(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    scope: &ImportScope,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    if caller.language == Language::CSharp {
        return of_static_using(intent, caller, scope, ctx);
    }
    scope
        .static_owners(&intent.method)
        .into_iter()
        .filter_map(|owner| seen_type(owner, caller.file_path, ctx))
        .find_map(|owner| resolve_in_type_hierarchy(owner, intent, ctx))
}

/// The same for the `using static` of C#: what a type declares, without what
/// it inherits. All those of the innermost namespace that have one of that
/// name are its overloads, and hide those of the namespaces around.
fn of_static_using(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    scope: &ImportScope,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    static_usings(caller, scope, ctx).find_map(|used| {
        let members = used.into_iter().flat_map(|SeenType { fqn, from }| {
            let member = format!("{fqn}.{}", intent.method);
            let mut own: Vec<Uuid> = ctx.declared_as(&member, from).collect();
            own.retain(|uuid| !ctx.is_shadowed_dependency(uuid, fqn));
            own
        });
        fitting(&members.collect::<Vec<_>>(), intent, ctx)
    })
}

/// Of the functions `declared`, the one taking exactly the arguments given,
/// before one that may take them, before the first.
fn fitting(declared: &[Uuid], intent: &CallIntent, ctx: &ResolutionContext<'_>) -> Option<Uuid> {
    let arity = |uuid: &Uuid| ctx.uuid_to_arg_count.and_then(|all| all.get(uuid).copied());
    let exact = |uuid: &&Uuid| intent.arg_count.is_some() && arity(uuid) == intent.arg_count;
    let may_fit = |uuid: &&Uuid| has_arity(uuid, intent, ctx);
    let fitting = declared.iter().find(exact);
    let fitting = fitting.or_else(|| declared.iter().find(may_fit));
    fitting.or_else(|| declared.first()).copied()
}

/// A function the file imports or its package declares, or a method of what
/// a lambda with a receiver is called on (`with(repo) { find() }`, or
/// `repo.with { find() }` in Groovy): the only one of that name the file can
/// see.
fn kotlin_function(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    scope: &ImportScope,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let name = intent.method.as_str();
    let fitting = |fqn: &str| {
        let declared: Vec<Uuid> = ctx.declared_as(fqn, caller.file_path).collect();
        fitting(&declared, intent, ctx)
    };
    if scope.imported(name).is_some() {
        return imported_member(scope, name, ctx).and_then(|(fqn, _)| fitting(fqn));
    }
    let of_scope = scope
        .implicit_candidates(name)
        .find_map(|fqn| fitting(&fqn));
    if of_scope.is_some() || is_standard(name, Some(LanguageFamily::Jvm)) {
        return of_scope;
    }
    let methods: Vec<Uuid> = ctx
        .name_to_uuids
        .get(name)?
        .iter()
        .copied()
        .filter(|uuid| is_method(uuid, ctx))
        .collect();
    resolve_homonym_fallback(&methods, intent.arg_count, Some(""), caller.file_path, ctx)
        .filter(|uuid| ctx.fqn_of(uuid) != Some(caller.fqn))
}

/// A function of the script the call is in: a member of no class.
fn script_function(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let named = ctx.name_to_uuids.get(&intent.method)?;
    let is_function = |uuid: &&Uuid| {
        ctx.file_of(uuid) == Some(caller.file_path)
            && is_method(uuid, ctx)
            && owner_of(uuid, ctx)
                .is_none_or(|owner| type_of_fqn(owner, caller.file_path, ctx).is_none())
    };
    named
        .iter()
        .find(is_function)
        .map(|uuid| disambiguate_overload(*uuid, intent, ctx))
}

/// A function declared in the body of one around the call, the innermost one
/// taking its arguments.
fn local_function(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let seen = ctx.modules.locals.seen_by(caller, &intent.method);
    seen.into_iter().find(|uuid| has_arity(uuid, intent, ctx))
}

/// A function declared among the statements of a C# file, in no type.
fn function_of_program(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let named = ctx.name_to_uuids.get(&intent.method)?;
    named
        .iter()
        .find(|uuid| {
            ctx.kind_of(uuid) == Some(&EntityKind::CSharpLocalFunction)
                && ctx.file_of(uuid) == Some(caller.file_path)
        })
        .copied()
}

/// The only declaration of the name called: the class rather than its
/// constructors, and no method of another class.
fn by_name(
    intent: &CallIntent,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let named = ctx.name_to_uuids.get(&intent.method)?;
    let is_constructor = |uuid: &Uuid| {
        owner_of(uuid, ctx).is_some_and(|owner| {
            owner.rsplit('.').next() == Some(intent.method.as_str())
                && type_of_fqn(owner, caller.file_path, ctx).is_some()
        })
    };
    let mut callable: Vec<Uuid> = named
        .iter()
        .copied()
        .filter(|uuid| !is_constructor(uuid))
        .collect();
    if callable.is_empty() {
        callable.clone_from(named);
    }
    let found = resolve_homonym_fallback(&callable, intent.arg_count, None, caller.file_path, ctx)?;
    let fqn = ctx.fqn_of(&found).unwrap_or("");
    let from = ctx.file_of(&found).unwrap_or(caller.file_path);
    let constructor = constructor_of(found, SeenType { fqn, from }, intent, ctx);
    Some(constructor.unwrap_or(found))
}
