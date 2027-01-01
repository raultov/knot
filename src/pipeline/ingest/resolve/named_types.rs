//! The type a path of names stands for in a file: what its imports and the
//! types around the name tell, where several packages, namespaces or modules
//! declare a type of that name (issue #45).

use uuid::Uuid;

use super::calls::{CallerScope, Language, lookup_in_type_hierarchy};
use super::context::ResolutionContext;
use super::cpp;
use super::hierarchy::{class_in, nested_class, superclasses};
use super::modules::{Denoted, Used};
use super::projects::SeenType;
use crate::models::{EntityKind, ImportScope};

/// What a path names in a file of a language whose FQNs hold the package or
/// the namespace: Java, Kotlin, Groovy and C#.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NamedType<'a> {
    Indexed(SeenType<'a>),
    /// What `members`, in turn, name from the indexed type `owner`, none of
    /// them a type: `Color.RED`, `Dsl.INSTANCE`.
    MemberOf {
        owner: SeenType<'a>,
        members: Vec<String>,
    },
    /// A type no loaded repository declares.
    External,
}

/// A capitalized identifier: `Outer`, `Zeta`, `Inner$1`.
pub(super) fn is_type_identifier(name: &str) -> bool {
    name.starts_with(char::is_uppercase) && is_identifier(name)
}

fn is_identifier(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// `LOG`, `MAX_SIZE`: a constant, unless it is an acronym.
fn is_constant_name(name: &str) -> bool {
    name.len() > 1 && !name.contains(char::is_lowercase)
}

/// The type some loaded repository declares as `fqn` for `file`: a function may
/// share it (`fun Repo(url: String): Repo`).
pub(super) fn type_of_fqn(fqn: &str, file: &str, ctx: &ResolutionContext<'_>) -> Option<Uuid> {
    let mut declared = ctx.declared_as(fqn, file);
    declared.find(|uuid| is_type(uuid, ctx))
}

/// The type `fqn` as code of `file` sees it, if some loaded repository
/// declares one.
pub(super) fn seen_type<'a>(
    fqn: &str,
    file: &'a str,
    ctx: &'a ResolutionContext<'_>,
) -> Option<SeenType<'a>> {
    type_of_fqn(fqn, file, ctx).and_then(|_| SeenType::indexed(fqn, file, ctx))
}

/// Whether `uuid` is a type, or may be one: its kind is not always known.
pub(super) fn is_type(uuid: &Uuid, ctx: &ResolutionContext<'_>) -> bool {
    ctx.kind_of(uuid).is_none_or(is_type_kind)
}

pub(super) fn is_type_kind(kind: &EntityKind) -> bool {
    kind.is_type_like() && !kind.is_namespace()
}

/// The function a Kotlin or Groovy file imports as `name`, by its FQN: that
/// of a member of a companion object is the one of a member of its type.
pub(super) fn imported_member<'a>(
    scope: &'a ImportScope,
    name: &str,
    ctx: &'a ResolutionContext<'_>,
) -> Option<(&'a str, &'a Uuid)> {
    let imported = scope.imported(name)?;
    let of_companion = || {
        let (owner, member) = imported.rsplit_once(".Companion.")?;
        ctx.fqn_to_uuid.get_key_value(&format!("{owner}.{member}"))
    };
    let found = ctx
        .fqn_to_uuid
        .get_key_value(imported)
        .or_else(of_companion);
    found.map(|(fqn, uuid)| (fqn.as_str(), uuid))
}

/// The types around `caller`, from the innermost to the outermost.
pub(super) fn enclosing_types<'a>(
    caller: &CallerScope<'a>,
    ctx: &'a ResolutionContext<'_>,
) -> impl Iterator<Item = SeenType<'a>> {
    let file = caller.file_path;
    scopes_around(caller.enclosing_class_fqn).filter_map(move |scope| seen_type(scope, file, ctx))
}

/// `a.b.C` → `a.b.C`, `a.b`, `a`.
pub(super) fn scopes_around(fqn: Option<&str>) -> impl Iterator<Item = &str> {
    std::iter::successors(fqn, |scope| Some(scope.rsplit_once('.')?.0))
}

/// The type `path` names where `caller` is. `None` when nothing tells: the
/// name of a value, or a file whose imports are not read.
pub(crate) fn named_type<'a>(
    path: &str,
    caller: &CallerScope<'a>,
    ctx: &'a ResolutionContext<'_>,
) -> Option<NamedType<'a>> {
    if caller.language == Language::Cpp {
        return cpp::cpp_type(path, caller, ctx);
    }
    let scope = ctx.import_scopes.get(caller.file_path)?;
    let names: Vec<&str> = path.split('.').collect();
    if !names.iter().all(|name| is_identifier(name)) {
        return None;
    }
    let is_type = is_type_identifier(names[0]);
    if is_type {
        let member = |around| member_type(around, names[0], ctx);
        let outer = member_of_object(names[0], caller.object_types, caller, ctx)
            .or_else(|| enclosing_types(caller, ctx).find_map(member));
        if let Some(outer) = outer {
            return Some(read_from(outer, &names[1..], ctx));
        }
    }
    let named = match caller.language {
        Language::Java | Language::Kotlin | Language::Groovy => {
            jvm_type(&names, scope, caller, ctx)
        }
        Language::CSharp => csharp_type(&names, scope, caller, ctx),
        _ => None,
    };
    if is_type && matches!(named, None | Some(NamedType::External)) {
        // `Key key;` in the `new Table() { … }` of the caller.
        let outer = member_of_object(names[0], caller.inner_object_types, caller, ctx);
        if let Some(outer) = outer {
            return Some(read_from(outer, &names[1..], ctx));
        }
    }
    named
}

/// The type `name` that one of `types`, those objects of `caller` without a
/// class of their own are made from, declares or inherits.
fn member_of_object<'a>(
    name: &str,
    types: &[String],
    caller: &CallerScope<'a>,
    ctx: &'a ResolutionContext<'_>,
) -> Option<SeenType<'a>> {
    let outside = CallerScope {
        object_types: &[],
        inner_object_types: &[],
        ..*caller
    };
    types
        .iter()
        .find_map(|made_from| match named_type(made_from, &outside, ctx)? {
            NamedType::Indexed(class) => member_type(class, name, ctx),
            _ => None,
        })
}

/// What `names` read from the type `outer`, in turn, stand for.
fn read_from<'a>(
    outer: SeenType<'a>,
    names: &[&str],
    ctx: &'a ResolutionContext<'_>,
) -> NamedType<'a> {
    let mut owner = outer;
    for (read, name) in names.iter().enumerate() {
        let rest = &names[read..];
        // The members of a companion object have the FQN of those of its type.
        let is_companion = *name == "Companion"
            || ctx.kind_of_fqn(&format!("{}.{name}", owner.fqn), owner.from)
                == Some(&EntityKind::KotlinCompanionObject);
        if is_companion && rest.len() > 1 {
            continue;
        }
        let member = member_type(owner, name, ctx).filter(|_| !is_companion);
        let Some(member) = member else {
            return NamedType::MemberOf {
                owner,
                members: rest.iter().map(ToString::to_string).collect(),
            };
        };
        owner = member;
    }
    NamedType::Indexed(owner)
}

/// The precedence of the JVM languages: a single-type import (by name, or by
/// the alias of Kotlin and Groovy), then a type of the caller's own package,
/// then an on-demand import. No code compiles where two of these give a type of
/// that name: the one the project of the caller declares is meant, as it may
/// use no other. A name found nowhere is one of the platform.
fn jvm_type<'a>(
    names: &[&str],
    scope: &ImportScope,
    caller: &CallerScope<'a>,
    ctx: &'a ResolutionContext<'_>,
) -> Option<NamedType<'a>> {
    let first_type = names.iter().position(|name| is_type_identifier(name))?;
    let (name, rest) = (names[first_type], &names[first_type + 1..]);
    // Read from a value or a package: `Limits.MAX`, `holder.CACHE`.
    let is_constant = is_constant_name(name) && ctx.name_to_uuids.contains_key(name);
    let imported = scope.imported(name).filter(|_| first_type == 0);
    let file = caller.file_path;
    let outer = if first_type > 0 {
        seen_type(&names[..=first_type].join("."), file, ctx)
    } else if let Some(imported) = imported {
        seen_type(imported, file, ctx)
    } else {
        let mut named = scope.implicit_candidates(name);
        let of_package = named.next().and_then(|fqn| seen_type(&fqn, file, ctx));
        of_package.or_else(|| {
            let imported = named.filter_map(|fqn| seen_type(&fqn, file, ctx));
            let imported: Vec<SeenType<'_>> = imported.collect();
            let is_own = |class: &&SeenType<'_>| ctx.projects.declare(**class, file, ctx);
            let own = imported.iter().find(is_own);
            own.or_else(|| imported.first()).copied()
        })
    };
    match outer {
        Some(outer) => Some(read_from(outer, rest, ctx)),
        None if is_constant && imported.is_none() => None,
        None => Some(NamedType::External),
    }
}

/// The type `member` names in the type `outer`: one that `outer` declares or
/// inherits (issue #229).
pub(super) fn member_type<'a>(
    outer: SeenType<'a>,
    member: &str,
    ctx: &'a ResolutionContext<'_>,
) -> Option<SeenType<'a>> {
    let declared = format!("{}.{member}", outer.fqn);
    seen_type(&declared, outer.from, ctx).or_else(|| {
        let found = lookup_in_type_hierarchy(outer, member, ctx)?;
        let fqn = ctx.fqn_of(&found).filter(|_| is_type(&found, ctx))?;
        let from = ctx.file_of(&found)?;
        Some(SeenType { fqn, from })
    })
}

/// The FQNs of the types of the repository called `name` that code of `file`
/// may mean, in declaration order.
pub(super) fn types_of_name<'a>(
    name: &str,
    file: &str,
    ctx: &'a ResolutionContext<'_>,
) -> impl Iterator<Item = &'a str> {
    let named = ctx.name_to_uuids.get(name).into_iter().flatten();
    let types =
        named.filter(move |uuid| is_type(uuid, ctx) && ctx.is_of_callable_language(uuid, file));
    types.filter_map(|uuid| ctx.fqn_of(uuid))
}

/// The FQNs of the local types whose path ends with `path` for `file`, each
/// once.
fn types_ending_with<'a>(path: &str, file: &str, ctx: &'a ResolutionContext<'_>) -> Vec<&'a str> {
    let last = path.rsplit('.').next().unwrap_or(path);
    let mut fqns: Vec<&str> = Vec::new();
    for fqn in types_of_name(last, file, ctx) {
        let is_named = fqn
            .strip_suffix(path)
            .is_some_and(|scope| scope.is_empty() || scope.ends_with('.'));
        if is_named && !fqns.contains(&fqn) {
            fqns.push(fqn);
        }
    }
    fqns
}

/// The type a `using static` of C# names, the first of these that exists: the
/// path `used`, read from the namespace `around` it is written in, from each
/// one around that, and from none (issue #298). A `using` of the file may
/// bring in the type its path starts with, never a namespace. A type of any
/// other namespace, whatever its path ends with, is not the one meant.
fn type_used<'a>(
    (around, used): (&str, &str),
    scope: &ImportScope,
    file: &'a str,
    ctx: &'a ResolutionContext<'_>,
) -> Option<SeenType<'a>> {
    let seen = |fqn: &str| {
        seen_type(fqn, file, ctx).or_else(|| {
            let (outer, nested) = fqn.rsplit_once('.')?;
            member_type(seen_type(outer, file, ctx)?, nested, ctx)
        })
    };
    if let Some(path) = used.strip_prefix("global::") {
        return seen(path);
    }
    let first = used.split('.').next()?;
    scopes_around(Some(around).filter(|around| !around.is_empty()))
        .find_map(|around| seen(&format!("{around}.{used}")))
        .or_else(|| seen(used))
        .or_else(|| {
            let brought = |by: &&String| seen(&format!("{by}.{first}")).is_some();
            let mut brought = scope.wildcards.iter().filter(brought);
            brought.find_map(|by| seen(&format!("{by}.{used}")))
        })
}

/// The namespaces around `caller`, the innermost first, then `""` for the file.
/// The types around it are among them: they hold no `using`.
fn namespaces_around<'a>(
    caller: &CallerScope<'a>,
    scope: &'a ImportScope,
) -> impl Iterator<Item = &'a str> {
    scopes_around(caller.enclosing_class_fqn)
        .chain(scopes_around(scope.package.as_deref()))
        .chain([""])
}

/// The types whose static members and nested types code of C# names alone at
/// `caller`: those a `using static` of each namespace around it names, the
/// innermost first, and then those of the whole file.
pub(super) fn static_usings<'a>(
    caller: &CallerScope<'a>,
    scope: &'a ImportScope,
    ctx: &'a ResolutionContext<'_>,
) -> impl Iterator<Item = Vec<SeenType<'a>>> {
    let file = caller.file_path;
    namespaces_around(caller, scope).map(move |namespace| {
        let used = scope.static_usings.iter();
        let used = used.filter_map(|used| used.split_once("::"));
        used.filter(|(around, _)| *around == namespace)
            .filter_map(|used| type_used(used, scope, file, ctx))
            .collect()
    })
}

/// The constant of C# that `name`, alone in a pattern at `caller`, stands for,
/// unless it is a type (issue #307). The nearest of them is meant: what each
/// type around declares or inherits, the innermost first, then what each
/// namespace around declares and its `using`s bring. With `is_type_first`, a
/// type of any of these scopes comes before a constant.
pub(super) fn constant_in_pattern(
    name: &str,
    is_type_first: bool,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let scope = ctx.import_scopes.get(caller.file_path)?;
    // What has that name in a scope: a constant, or none inside for a type.
    let named_in = |around: SeenType<'_>| {
        let fqn = match around.fqn {
            "" => name.to_string(),
            around => format!("{around}.{name}"),
        };
        let mut declared = ctx.declared_as(&fqn, around.from);
        declared.find_map(|uuid| match ctx.kind_of(&uuid) {
            Some(EntityKind::CSharpConstant) => Some(Some(uuid)),
            _ => is_type(&uuid, ctx).then_some(None),
        })
    };
    let of_types = enclosing_types(caller, ctx).flat_map(|class| superclasses(class, ctx));
    // An alias is that of a type.
    let alias = scope.imported(name).map(|_| None);
    let namespaces = namespaces_around(caller, scope).zip(static_usings(caller, scope, ctx));
    let of_namespaces = namespaces.flat_map(|(namespace, used)| {
        // Nothing tells which namespace the other `using`s are in.
        let brought = scope.wildcards.iter().filter(move |_| namespace.is_empty());
        let fqns = std::iter::once(namespace).chain(brought.map(String::as_str));
        fqns.map(|fqn| caller.sees(fqn)).chain(used)
    });
    of_types
        .filter_map(named_in)
        .chain(alias)
        .chain(of_namespaces.filter_map(named_in))
        .min_by_key(|constant| is_type_first && constant.is_some())
        .flatten()
}

/// C#: an alias of the file, then a type of the namespaces around the caller,
/// the innermost first, then one of the namespaces the file uses, or nested in
/// a type of a `using static`. A project may use others for all its files: a
/// type of another namespace is meant when it is the only one of its name.
fn csharp_type<'a>(
    names: &[&str],
    scope: &ImportScope,
    caller: &CallerScope<'a>,
    ctx: &'a ResolutionContext<'_>,
) -> Option<NamedType<'a>> {
    let mut names = names.to_vec();
    if let Some(aliased) = scope.imported(names[0]) {
        names.splice(..1, aliased.split('.'));
    }
    let in_scope = |path: &str| {
        let used = static_usings(caller, scope, ctx).flatten();
        scopes_around(caller.enclosing_class_fqn)
            .chain(scopes_around(scope.package.as_deref()))
            .map(|around| format!("{around}.{path}"))
            .chain([path.to_string()])
            .chain(scope.wildcards.iter().map(|used| format!("{used}.{path}")))
            .chain(used.map(|class| format!("{}.{path}", class.fqn)))
            .find_map(|fqn| seen_type(&fqn, caller.file_path, ctx))
    };
    let file = caller.file_path;
    let is_value = |name: &str| {
        let mut named = ctx.name_to_uuids.get(name).into_iter().flatten();
        named.any(|uuid| ctx.is_of_callable_language(uuid, file))
    };
    let mut is_ambiguous = false;
    for read in (1..=names.len()).rev() {
        if !is_type_identifier(names[read - 1]) {
            continue;
        }
        let path = names[..read].join(".");
        let named =
            in_scope(&path).or_else(|| match types_ending_with(&path, file, ctx).as_slice() {
                [only] => SeenType::indexed(only, file, ctx),
                several => {
                    is_ambiguous |= !several.is_empty();
                    None
                }
            });
        if let Some(outer) = named {
            return Some(read_from(outer, &names[read..], ctx));
        }
    }
    // A property is capitalized as a type is, and so is a namespace.
    let is_type = names.iter().all(|name| is_type_identifier(name)) && !is_value(names[0]);
    let is_known = is_ambiguous || ctx.declared_as(&names.join("."), file).next().is_some();
    (is_type && !is_known).then_some(NamedType::External)
}

/// The type `path` names in a JavaScript, TypeScript or Python file: `None`
/// when nothing tells, and none inside when it is one no loaded repository
/// declares.
fn module_type(
    path: &str,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Option<Uuid>> {
    let scope = ctx.import_scopes.get(caller.file_path)?;
    let followed = ctx.modules.denoted(path, caller, scope, Used::AsType);
    let of_kind = |uuid: Uuid| Some(uuid).filter(|uuid| is_type(uuid, ctx));
    let last = path.rsplit('.').next().unwrap_or(path);
    let last = caller.as_declared(last);
    match followed.denoted {
        Denoted::Declared(uuid) if followed.rest.is_empty() => Some(of_kind(uuid)),
        Denoted::Declared(uuid) => Some(nested_class(uuid, &followed.rest, ctx)),
        Denoted::Module(modules) => {
            let default = ctx.modules.default_export(&modules, last, Used::AsType);
            Some(default.and_then(of_kind))
        }
        Denoted::Foreign => Some(dependency_type(last, ctx)),
        Denoted::Missing(_) => Some(None),
        Denoted::Unknown => None,
        Denoted::Undeclared => {
            let nested = enclosing_class_named(path, caller, ctx);
            let is_module = scope.is_module() || caller.language == Language::Python;
            let ambient = || ctx.modules.ambient(path).and_then(of_kind);
            match nested.or_else(ambient) {
                Some(uuid) => Some(Some(uuid)),
                None => is_module.then_some(None),
            }
        }
    }
}

/// The class `path` names among those declared in the classes around
/// `caller`.
fn enclosing_class_named(
    path: &str,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let names: Vec<&str> = path.split('.').collect();
    let around = scopes_around(caller.enclosing_class_fqn.or(caller.enclosing_class));
    around
        .filter_map(|class| class_in(caller.file_path, class, caller.line, ctx))
        .find_map(|class| nested_class(class, &names, ctx))
}

/// The only type named `name` the dependency repositories declare.
fn dependency_type(name: &str, ctx: &ResolutionContext<'_>) -> Option<Uuid> {
    let named = ctx.name_to_uuids.get(name)?.iter();
    let mut types = named.filter(|uuid| ctx.dependency_uuids.contains(uuid) && is_type(uuid, ctx));
    let only = types.next().copied()?;
    types.next().is_none().then_some(only)
}

/// The function or the constant of the path `path`, which a JVM file imports.
fn imported_value(
    path: &str,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let (owner, member) = path.rsplit_once('.')?;
    // The members of a companion object have the FQN of those of its type.
    let owner = owner.strip_suffix(".Companion").unwrap_or(owner);
    match seen_type(owner, caller.file_path, ctx) {
        Some(owner) => lookup_in_type_hierarchy(owner, member, ctx),
        None => read_as(path, caller.file_path, ctx),
    }
}

/// The function or the constant that `name`, which is no type, stands for in
/// a JVM file: the one of that path, or the one the file imports or its
/// package declares by that name.
pub(super) fn named_value(
    name: &str,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    if name.contains('.') {
        return imported_value(name, caller, ctx);
    }
    let scope = ctx.import_scopes.get(caller.file_path)?;
    match scope.imported(name) {
        Some(imported) => imported_value(imported, caller, ctx),
        None => scope
            .implicit_candidates(name)
            .find_map(|fqn| read_as(&fqn, caller.file_path, ctx)),
    }
}

/// What the path `fqn` that code of `file` reads stands for: a function may
/// share the path of a property, which is the value.
fn read_as(fqn: &str, file: &str, ctx: &ResolutionContext<'_>) -> Option<Uuid> {
    let is_value = |uuid: &Uuid| ctx.kind_of(uuid).is_some_and(EntityKind::is_value);
    let declared = ctx.declared_as(fqn, file);
    declared.min_by_key(|uuid| !is_value(uuid))
}

/// What `name`, used as a value in a JavaScript, TypeScript or Python file or
/// imported by a JVM one, stands for. `None` when nothing tells, and none
/// inside when no loaded repository declares it.
pub(super) fn referenced_value(
    name: &str,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Option<Uuid>> {
    if matches!(caller.language, Language::Java | Language::Kotlin) && name.contains('.') {
        return Some(imported_value(name, caller, ctx));
    }
    if !matches!(caller.language, Language::JavaScript | Language::Python) {
        return None;
    }
    let scope = ctx.import_scopes.get(caller.file_path)?;
    let index = ctx.modules;
    let followed = index.denoted(name, caller, scope, Used::Read);
    match followed.denoted {
        Denoted::Declared(uuid) => Some(Some(uuid)),
        // `const db = require('./db')` declares a name for the module.
        Denoted::Module(modules) => Some(
            index
                .own_name(caller.file_path, name)
                .or_else(|| index.default_export(&modules, name, Used::Read)),
        ),
        Denoted::Foreign => Some(dependency_type(caller.as_declared(name), ctx)),
        Denoted::Missing(_) => Some(None),
        Denoted::Unknown => None,
        Denoted::Undeclared => {
            let is_module = scope.is_module() || caller.language == Language::Python;
            match enclosing_class_named(name, caller, ctx).or_else(|| index.ambient(name)) {
                Some(uuid) => Some(Some(uuid)),
                None => is_module.then_some(None),
            }
        }
    }
}

/// What a reference to the type `name` made by `caller` leads to: the type,
/// or the constant read from one (`Color.RED`). `None` when nothing tells,
/// and none inside when it is one no loaded repository declares.
pub(super) fn referenced_type(
    name: &str,
    caller: &CallerScope<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Option<Uuid>> {
    match caller.language {
        Language::JavaScript | Language::Python => return module_type(name, caller, ctx),
        Language::Cpp => return Some(cpp::referenced_cpp_type(name, caller, ctx)),
        _ => {}
    }
    // What a `using static` names, the only one written so.
    if caller.language == Language::CSharp
        && let Some(used) = name.split_once("::")
    {
        let scope = ctx.import_scopes.get(caller.file_path)?;
        let class = type_used(used, scope, caller.file_path, ctx);
        return Some(class.and_then(|class| type_of_fqn(class.fqn, class.from, ctx)));
    }
    let is_jvm = matches!(
        caller.language,
        Language::Java | Language::Kotlin | Language::Groovy
    );
    let value = || is_jvm.then(|| named_value(name, caller, ctx)).flatten();
    match named_type(name, caller, ctx) {
        Some(NamedType::Indexed(class)) => Some(type_of_fqn(class.fqn, class.from, ctx)),
        // The type, when what is read from it is not indexed.
        Some(NamedType::MemberOf { owner, members }) => Some(
            lookup_in_type_hierarchy(owner, &members[0], ctx)
                .or_else(|| type_of_fqn(owner.fqn, owner.from, ctx)),
        ),
        Some(NamedType::External) => Some(value()),
        None => value().map(Some),
    }
}
