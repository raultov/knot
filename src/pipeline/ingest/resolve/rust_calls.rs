//! What the references of a Rust file name: the functions and methods it
//! calls, the macros it invokes and the types it uses.
//!
//! The parser tells where each name comes from, as far as its file does, by
//! paths ([`super::rust_paths`]). A method called on a value is that of its
//! type, whatever the variable is called and whatever other types declare a
//! method of that name (issue #206).

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet, VecDeque};

use uuid::Uuid;

use super::calls::{overloads_of, resolve_homonym_fallback, snake_to_camel};
use super::context::ResolutionContext;
use super::rust_paths::{Reexports, WrittenPath, crate_of, is_untold, simple_name};
use super::rust_targets::{Targets, is_of_binary, package_of, within_package};
use crate::db::graph::{EntityMappings, RustType};
use crate::models::{
    EntityKind, LanguageFamily, ReferenceIntent, RelationshipType, ResolutionEntity, RustFileFacts,
};
use crate::pipeline::files::shared_directories;
use crate::pipeline::parser::languages::rust::GLOB;

/// The std types called with the methods of another one.
const DEREFS: &[(&str, &str)] = &[
    ("String", "str"),
    ("PathBuf", "Path"),
    ("OsString", "OsStr"),
    ("CString", "CStr"),
];

/// The types read at most from what a value is used as, two aliases naming
/// each other.
const MAX_TYPES: usize = 32;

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

/// The macros of the std, which no crate brings in.
const STD_MACROS: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_ne",
    "cfg",
    "column",
    "compile_error",
    "concat",
    "dbg",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "env",
    "eprint",
    "eprintln",
    "file",
    "format",
    "format_args",
    "include",
    "include_bytes",
    "include_str",
    "line",
    "matches",
    "module_path",
    "option_env",
    "panic",
    "print",
    "println",
    "stringify",
    "thread_local",
    "todo",
    "unimplemented",
    "unreachable",
    "vec",
    "write",
    "writeln",
];

/// A method of a trait: a default one, or that of an `impl` block for
/// `self_type`. A type or trait outside the index has its simple name in place
/// of its FQN, and any type [`GLOB`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct TraitMethod {
    fqn: String,
    of_trait: String,
    self_type: Option<String>,
}

/// What the Rust files say for the references of others.
#[derive(Debug, Default)]
pub(crate) struct RustIndex {
    /// The types and traits by simple name, each FQN once.
    types: HashMap<String, Vec<RustType>>,
    reexports: Reexports,
    /// The crates of the index, named as paths name them.
    crates: HashSet<String>,
    /// FQN of a type → the paths of what its values are used as: the type an
    /// alias names, the target of `Deref`, the supertraits of a trait.
    used_as: HashMap<String, Vec<String>>,
    /// The methods of traits, by name.
    trait_methods: HashMap<String, Vec<TraitMethod>>,
    /// The `(trait, type)` pairs implemented, named as [`TraitMethod`] does.
    implemented: HashSet<(String, String)>,
    /// The names each file of the batch imports, by its path.
    files: HashMap<String, RustFileFacts>,
    /// The entities compiled for the tests alone.
    tests: HashSet<Uuid>,
    /// The FQNs of what the dependencies give to be called: their functions,
    /// methods and macros. [`fqn_of`] reads them.
    dependency_fqns: HashMap<Uuid, String>,
    /// How each file names what its crates declare.
    targets: Targets,
}

/// What the entities of an index tell of its Rust code.
#[derive(Debug, Default)]
pub(crate) struct RustNames {
    /// See [`RustIndex::crates`].
    pub(crate) crates: HashSet<String>,
    /// See [`RustIndex::tests`].
    pub(crate) tests: HashSet<Uuid>,
    /// See [`RustIndex::dependency_fqns`].
    pub(crate) dependency_fqns: HashMap<Uuid, String>,
}

impl RustNames {
    pub(crate) fn of(mappings: &EntityMappings) -> Self {
        let kind_of = |uuid: &Uuid| mappings.target_kinds.get(uuid);
        // By their packages, and by what their files declare: a library may
        // be called otherwise than its package.
        let is_package = |uuid: &Uuid| kind_of(uuid) == Some(&EntityKind::CargoPackage);
        let packages = mappings
            .name_to_uuids
            .iter()
            .filter(|(_, uuids)| uuids.iter().any(is_package))
            .map(|(name, _)| name.replace('-', "_"));
        let is_rust = |uuid: &Uuid| mappings.families.get(uuid) == Some(&LanguageFamily::Rust);
        let of_rust = || {
            let declared = mappings.fqn_to_uuid.iter();
            declared.filter(|(_, uuid)| is_rust(uuid))
        };
        let declaring = of_rust()
            .filter(|(fqn, _)| fqn.contains("::"))
            .map(|(fqn, _)| crate_of(fqn).to_string());
        let is_called = |uuid: &Uuid| {
            matches!(
                kind_of(uuid),
                Some(EntityKind::RustFunction | EntityKind::RustMethod | EntityKind::RustMacroDef)
            )
        };
        let is_foreign = |uuid: &Uuid| mappings.dependency_uuids.contains(uuid);
        Self {
            crates: packages.chain(declaring).collect(),
            tests: mappings.test_entities.clone(),
            dependency_fqns: of_rust()
                .filter(|(_, uuid)| is_foreign(uuid) && is_called(uuid))
                .map(|(fqn, uuid)| (*uuid, fqn.clone()))
                .collect(),
        }
    }
}

impl RustIndex {
    /// The index of `types` and of the `facts` of every file, those of the
    /// `batch` included, named as `targets` does.
    pub(crate) fn new(
        types: Vec<(Uuid, RustType)>,
        facts: &[RustFileFacts],
        batch: &[ResolutionEntity],
        names: RustNames,
        targets: Targets,
    ) -> Self {
        let mut types: Vec<RustType> = types.into_iter().map(|(_, found)| found).collect();
        // A walk of the batch and of the graph gives a type more than once.
        types.sort_by(|a, b| a.fqn.cmp(&b.fqn));
        types.dedup();
        let reexports = facts.iter().flat_map(|facts| &facts.reexports);
        let mut index = Self {
            reexports: Reexports::new(reexports.chain(targets.reexports())),
            crates: names.crates,
            files: batch
                .iter()
                .filter(|entity| !entity.rust_file.imported.is_empty())
                .map(|entity| (entity.file_path.clone(), entity.rust_file.clone()))
                .collect(),
            tests: names.tests,
            dependency_fqns: names.dependency_fqns,
            targets,
            ..Self::default()
        };
        for found in types {
            index
                .types
                .entry(found.name.clone())
                .or_default()
                .push(found);
        }
        // A block may be written of another path than that of its type.
        let mut used_as: HashMap<String, Vec<String>> = HashMap::new();
        for (path, targets) in index.reexports.types_used_as_others() {
            let types = index.types_named(path);
            let fqn = types.first().map_or(path, |found| &found.fqn);
            let known = used_as.entry(fqn.clone()).or_default();
            known.extend(targets.iter().cloned());
        }
        index.used_as = used_as;
        for recorded in facts.iter().flat_map(|facts| &facts.trait_methods) {
            index.add_trait_method(recorded);
        }
        index
    }

    /// Add one of [`RustFileFacts::trait_methods`].
    fn add_trait_method(&mut self, recorded: &str) {
        let Some((fqn, of)) = recorded.split_once('=') else {
            return;
        };
        let (of_trait, self_type) = match of.split_once(" for ") {
            Some((of_trait, self_type)) => (of_trait, Some(self.name_of(self_type))),
            None => (of, None),
        };
        let of_trait = self.name_of(of_trait);
        if fqn.is_empty() {
            self.implemented
                .extend(self_type.map(|self_type| (of_trait, self_type)));
            return;
        }
        let method = TraitMethod {
            fqn: fqn.to_string(),
            of_trait,
            self_type,
        };
        let methods = self
            .trait_methods
            .entry(simple_name(fqn).to_string())
            .or_default();
        if !methods.contains(&method) {
            methods.push(method);
        }
    }

    fn written<'a>(&'a self, path: &'a str) -> WrittenPath<'a> {
        WrittenPath {
            path,
            reexports: &self.reexports,
            crates: &self.crates,
        }
    }

    /// The types and traits `path` names, one under several `cfg` perhaps.
    fn types_named(&self, path: &str) -> Vec<&RustType> {
        let of_name = |name: &str| self.types.get(name).map_or(&[][..], Vec::as_slice);
        let exact = |fqn: &str| {
            let named = of_name(simple_name(fqn)).iter();
            let named: Vec<&RustType> = named.filter(|found| found.fqn == fqn).collect();
            (!named.is_empty()).then_some(named)
        };
        self.written(path)
            .find(exact, |name| {
                of_name(name)
                    .iter()
                    .map(|found| found.fqn.as_str())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// How [`TraitMethod`] names the type or trait of `path`, an alias being
    /// that of the type it names.
    fn name_of(&self, path: &str) -> String {
        let types = self.types_named(path);
        let Some(found) = types.first() else {
            return simple_name(path).to_string();
        };
        match self.used_as.get(&found.fqn).map(Vec::as_slice) {
            Some([target]) if found.is_alias && target != path => {
                let aliased = self.types_named(target);
                aliased
                    .first()
                    .map_or(&found.fqn, |found| &found.fqn)
                    .clone()
            }
            _ => found.fqn.clone(),
        }
    }

    /// Whether a trait is implemented for a type of one of `names`.
    fn implements(&self, of_trait: &str, names: &[&str]) -> bool {
        names.iter().any(|name| {
            self.implemented
                .contains(&(of_trait.to_string(), name.to_string()))
        })
    }

    /// Whether `method` is one that a crate of the package of `of_type` gives
    /// it in a trait implementation, whose methods have the path `owner`: that
    /// of its file, `impl From<Args> for demo::Disk`.
    fn is_implemented_in(&self, owner: &str, method: &str, of_type: &RustType) -> bool {
        let is_it = |found: &TraitMethod| {
            let path = found.fqn.strip_suffix(method);
            path.and_then(|path| path.strip_suffix("::")) == Some(owner)
                && found.self_type.as_ref() == Some(&of_type.fqn)
        };
        let methods = self.trait_methods.get(method).into_iter().flatten();
        package_of(owner) == package_of(&of_type.fqn) && methods.into_iter().any(is_it)
    }

    /// The types a value of the types `receiver_types` has the methods of:
    /// those types, then what each one is used as.
    fn reached<'a>(&'a self, receiver_types: &'a [Cow<'_, str>]) -> Vec<Reached<'a>> {
        let mut pending: VecDeque<&str> = receiver_types.iter().map(AsRef::as_ref).collect();
        let mut seen: HashSet<&str> = HashSet::new();
        let mut reached = Vec::new();
        while let Some(path) = pending.pop_front()
            && reached.len() < MAX_TYPES
        {
            if !seen.insert(path) {
                continue;
            }
            let types = self.types_named(path);
            if let Some(found) = types.first() {
                let used_as = self.used_as.get(&found.fqn).into_iter().flatten();
                pending.extend(used_as.map(String::as_str));
            } else {
                reached.push(Reached::Other(path));
            }
            reached.extend(types.into_iter().map(Reached::Known));
        }
        reached
    }
}

/// What makes a reference.
#[derive(Debug, Clone, Copy)]
struct Caller<'a> {
    fqn: &'a str,
    file: &'a str,
    /// Whether it is compiled for the tests alone.
    is_test: bool,
}

/// Whether `fqn` is of a file outside of any library, as those of tests and
/// examples are.
fn is_of_target(fqn: &str) -> bool {
    fqn.starts_with("__")
}

impl Caller<'_> {
    /// Whether what is declared as `fqn` may be compiled with it: the code of
    /// a library uses none of its tests.
    fn may_use(&self, fqn: Option<&str>, is_test: bool) -> bool {
        (self.is_test || !is_test) && (is_of_target(self.fqn) || !fqn.is_some_and(is_of_target))
    }

    /// Whether one of its crates may have what is declared as `fqn`: a library
    /// has nothing of the binaries beside it (issue #297).
    fn has(&self, fqn: &str, ctx: &ResolutionContext<'_>) -> bool {
        ctx.rust.targets.sees(self.file, fqn)
    }

    /// Whether the method `name` declared as `fqn` is one of its crates, or of a
    /// trait they may have: a library calls what a binary gives it.
    fn reaches(&self, fqn: &str, name: &str, ctx: &ResolutionContext<'_>) -> bool {
        let methods = ctx.rust.trait_methods.get(name).into_iter().flatten();
        let mut traits = methods.filter(|found| found.fqn == fqn);
        self.has(fqn, ctx) || traits.any(|found| self.has(&found.of_trait, ctx))
    }

    /// Whether `uuid` may be compiled with it.
    fn is_compiled_with(&self, uuid: &Uuid, ctx: &ResolutionContext<'_>) -> bool {
        self.may_use(ctx.fqn_of(uuid), ctx.rust.tests.contains(uuid))
            || ctx
                .file_of(uuid)
                .is_some_and(|file| file != self.file && ctx.are_compiled_together(file, self.file))
    }

    /// Whether it may call `uuid` by a name nothing tells.
    fn sees(&self, uuid: &Uuid, ctx: &ResolutionContext<'_>) -> bool {
        self.is_compiled_with(uuid, ctx) && ctx.is_callable_from(uuid, self.file)
    }
}

/// A type a call is made on.
#[derive(Debug, Clone, Copy)]
enum Reached<'a> {
    Known(&'a RustType),
    /// The path of one the index does not hold, or that a macro declares.
    Other(&'a str),
}

impl<'a> Reached<'a> {
    fn of_trait(self) -> Option<&'a RustType> {
        match self {
            Self::Known(found) if found.is_trait => Some(found),
            _ => None,
        }
    }

    /// How [`TraitMethod`] names it.
    fn name(self) -> &'a str {
        match self {
            Self::Known(found) => &found.fqn,
            Self::Other(path) => simple_name(path),
        }
    }
}

/// The FQN of a local entity, or of what a dependency gives to be called:
/// [`ResolutionContext::fqn_of`] has none for the entities of other
/// repositories (issue #320).
fn fqn_of<'a>(uuid: &Uuid, ctx: &'a ResolutionContext<'_>) -> Option<&'a str> {
    let of_dependency = || ctx.rust.dependency_fqns.get(uuid).map(String::as_str);
    ctx.fqn_of(uuid).or_else(of_dependency)
}

fn kind_is(uuid: &Uuid, kind: &EntityKind, ctx: &ResolutionContext<'_>) -> bool {
    ctx.kind_of(uuid) == Some(kind)
}

/// Whether a path naming `uuid` may be called: a function, a tuple struct, or
/// a constant holding a function.
fn is_callee(uuid: &Uuid, ctx: &ResolutionContext<'_>) -> bool {
    matches!(
        ctx.kind_of(uuid),
        Some(
            EntityKind::RustFunction
                | EntityKind::RustMethod
                | EntityKind::RustStruct
                | EntityKind::RustConstant
                | EntityKind::RustStatic
        )
    )
}

/// The first of the entities declared as `fqn` that `accepts` keeps. The FQNs
/// of tests and examples do not tell their package: of these, the nearest to
/// the caller.
fn declared_as(
    fqn: &str,
    accepts: impl Fn(&Uuid) -> bool,
    caller: &Caller<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let first = ctx.fqn_to_uuid.get(fqn)?;
    let mut declared = overloads_of(fqn, first, ctx).iter();
    if !is_of_target(fqn) {
        return declared.find(|uuid| accepts(uuid)).copied();
    }
    let distance = |uuid: &&Uuid| {
        let file = ctx.file_of(uuid);
        Reverse(file.map(|file| shared_directories(file, caller.file)))
    };
    let accepted = declared.filter(|uuid| accepts(uuid));
    accepted.min_by_key(distance).copied()
}

/// The FQNs of the entities called `name` that `accepts` keeps.
fn fqns_named<'a>(
    name: &str,
    accepts: impl Fn(&Uuid) -> bool,
    ctx: &'a ResolutionContext<'_>,
) -> Vec<&'a str> {
    let named = ctx.name_to_uuids.get(name).into_iter().flatten();
    let kept = named.filter(|uuid| accepts(uuid));
    kept.filter_map(|uuid| fqn_of(uuid, ctx)).collect()
}

/// What a reference of the Rust `entity` names and the edge it makes, `None`
/// for one its language does not make.
pub(super) fn resolve_rust_intent(
    intent: &ReferenceIntent,
    entity: &ResolutionEntity,
    ctx: &ResolutionContext<'_>,
) -> Option<(Option<Uuid>, RelationshipType)> {
    let caller = Caller {
        fqn: ctx.fqn_of(&entity.uuid).unwrap_or(&entity.fqn),
        file: &entity.file_path,
        is_test: entity.is_test_context,
    };
    let written = |path| ctx.rust.targets.written(caller.file, path);
    let (target, rel_type) = match intent {
        ReferenceIntent::RustPathCall { path, .. } => (
            called_by_path(&written(path), &caller, ctx),
            RelationshipType::Calls,
        ),
        ReferenceIntent::RustTypedCall {
            method,
            receiver_types,
            ..
        } => {
            let types: Vec<Cow<'_, str>> = receiver_types.iter().map(|t| written(t)).collect();
            (
                called_on_types(method, &types, &caller, ctx),
                RelationshipType::Calls,
            )
        }
        ReferenceIntent::Call {
            method, receiver, ..
        } => (
            match receiver {
                Some(receiver) => called_on_value(method, receiver, &caller, ctx),
                None => called_by_name(method, &caller, ctx),
            },
            RelationshipType::Calls,
        ),
        ReferenceIntent::RustMacroCall { macro_name, .. } => (
            invoked(&written(macro_name), &caller, ctx),
            RelationshipType::MacroCalls,
        ),
        ReferenceIntent::TypeReference { type_name, .. } => (
            referred_to(&written(type_name), &caller, ctx),
            RelationshipType::References,
        ),
        _ => return None,
    };
    Some((target, rel_type))
}

/// What a file refers to by `path`: a type, or whatever a `use` imports.
fn referred_to(path: &str, caller: &Caller<'_>, ctx: &ResolutionContext<'_>) -> Option<Uuid> {
    let is_type = |uuid: &Uuid| ctx.kind_of(uuid).is_some_and(EntityKind::is_type_like);
    let is_rust = |uuid: &Uuid| ctx.families.get(uuid) == Some(&LanguageFamily::Rust);
    let exact = |fqn: &str| {
        declared_as(fqn, is_type, caller, ctx).or_else(|| declared_as(fqn, is_rust, caller, ctx))
    };
    ctx.rust.written(path).find(exact, |name| {
        let named = ctx.rust.types.get(name).into_iter().flatten();
        named.map(|found| found.fqn.as_str()).collect()
    })
}

/// The macro invoked as `path`. One the file neither declares nor imports is
/// declared before its module, wherever that is in the crate, or brought in
/// by `#[macro_use] extern crate`.
fn invoked(path: &str, caller: &Caller<'_>, ctx: &ResolutionContext<'_>) -> Option<Uuid> {
    let is_macro = |uuid: &Uuid| kind_is(uuid, &EntityKind::RustMacroDef, ctx);
    let exact = |fqn: &str| declared_as(fqn, is_macro, caller, ctx);
    let written = ctx.rust.written(path);
    let told = written.exactly(exact).or_else(|| {
        let of_name = |name: &str| fqns_named(name, is_macro, ctx);
        written.last().only_of_crate(exact, of_name)
    });
    told.or_else(|| {
        let name = simple_name(path);
        if !is_untold(written.last().path) || STD_MACROS.contains(&name) {
            return None;
        }
        // `#[macro_export]` gives a macro a path at the root of its crate.
        let libraries = ctx.rust.crates.iter().filter(|name| !is_of_binary(name));
        let exported = libraries.filter_map(|crate_name| {
            let path = format!("{crate_name}::{name}");
            let is_given = ctx.rust.reexports.gives(&path);
            is_given.then(|| ctx.rust.written(&path).exactly(exact))?
        });
        only_one(exported)
    })
}

/// The only one of `found`, given any number of times.
fn only_one(found: impl Iterator<Item = Uuid>) -> Option<Uuid> {
    let mut found = found.collect::<HashSet<Uuid>>().into_iter();
    found.next().filter(|_| found.next().is_none())
}

/// The function called as `path`, which is proof enough that the caller sees
/// it.
fn called_by_path(path: &str, caller: &Caller<'_>, ctx: &ResolutionContext<'_>) -> Option<Uuid> {
    let is_called = |uuid: &Uuid| is_callee(uuid, ctx);
    let is_function = |uuid: &Uuid| kind_is(uuid, &EntityKind::RustFunction, ctx);
    let exact = |fqn: &str| {
        let function = declared_as(fqn, is_function, caller, ctx);
        function.or_else(|| declared_as(fqn, is_called, caller, ctx))
    };
    let written = ctx.rust.written(path);
    let by_name = || {
        let is_of_index = written.is_of_index();
        is_of_index.then(|| called_by_name(simple_name(path), caller, ctx))?
    };
    written.exactly(exact).or_else(by_name).or_else(|| {
        let is_seen = |uuid: &Uuid| is_function(uuid) && caller.sees(uuid, ctx);
        written.only_of_crate(exact, |name| fqns_named(name, is_seen, ctx))
    })
}

/// The function a call of `name` names though no path tells it: one of a file
/// compiled with the caller's (`include!("x.rs")`), or a C one an `extern`
/// block declares.
fn called_by_name(name: &str, caller: &Caller<'_>, ctx: &ResolutionContext<'_>) -> Option<Uuid> {
    let named = ctx.name_to_uuids.get(name)?;
    let is_compiled_with = |uuid: &&Uuid| {
        kind_is(uuid, &EntityKind::RustFunction, ctx)
            && ctx.file_of(uuid).is_some_and(|file| {
                file != caller.file && ctx.are_compiled_together(file, caller.file)
            })
    };
    if let Some(uuid) = named.iter().find(is_compiled_with) {
        return Some(*uuid);
    }
    let foreign: Vec<Uuid> = named
        .iter()
        .copied()
        .filter(|uuid| ctx.families.get(uuid) != Some(&LanguageFamily::Rust))
        .filter(|uuid| ctx.is_of_callable_language(uuid, caller.file))
        .collect();
    resolve_homonym_fallback(&foreign, None, None, caller.file, ctx)
}

/// The method a call of `method` on the types `receiver_types`
/// ([`ReferenceIntent::RustTypedCall`]) names:
///
/// 1. the one a type declares, in any of its `impl` blocks, a default one for
///    a trait (`dyn Store`, `T: Store`), or that of what it is used as: the
///    type an alias names, the target of `Deref`, a supertrait;
/// 2. for a trait, whose methods without a body are not entities, that of its
///    `impl` for the type (`<Disk as Store>::open`), else the only one of
///    those implementing it;
/// 3. else one a trait in scope gives the type: a default method, or one of
///    an `impl` block for a type of another crate or for any type.
///
/// `None` for a method of a type outside the index (`Vec::len`), or of a
/// trait derived or declared outside it.
fn called_on_types(
    method: &str,
    receiver_types: &[Cow<'_, str>],
    caller: &Caller<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let reached = ctx.rust.reached(receiver_types);
    let declared = reached
        .iter()
        .find_map(|found| declared_member(*found, method, caller, ctx));
    if declared.is_some() {
        return declared;
    }

    let traits: HashSet<&str> = reached
        .iter()
        .filter_map(|found| found.of_trait())
        .map(|found| found.fqn.as_str())
        .collect();
    let mut names: Vec<&str> = reached.iter().map(|found| found.name()).collect();
    let derefs = DEREFS.iter().filter(|(from, _)| names.contains(from));
    let derefs: Vec<&str> = derefs.map(|(_, to)| *to).collect();
    names.extend(derefs);
    let methods = ctx.rust.trait_methods.get(method);
    let methods = methods.map_or(&[][..], Vec::as_slice);
    let is_for = |found: &TraitMethod, names: &[&str]| {
        let self_type = found.self_type.as_deref();
        self_type.is_some_and(|self_type| names.contains(&self_type))
    };
    let of_traits: Vec<&TraitMethod> = methods
        .iter()
        .filter(|found| traits.contains(found.of_trait.as_str()))
        .collect();
    let of_types: Vec<&TraitMethod> = of_traits
        .iter()
        .copied()
        .filter(|found| is_for(found, &names))
        .collect();
    let found =
        only_method(&of_types, caller, ctx).or_else(|| only_method(&of_traits, caller, ctx));
    if found.is_some() {
        return found;
    }

    names.push(GLOB);
    let imported = ctx.rust.files.get(caller.file);
    let given: Vec<&TraitMethod> = methods
        .iter()
        .filter(|found| {
            imported.is_some_and(|names| names.may_import(simple_name(&found.of_trait)))
        })
        .filter(|found| caller.has(&found.fqn, ctx))
        .filter(|found| match &found.self_type {
            Some(_) => is_for(found, &names),
            None => ctx.rust.implements(&found.of_trait, &names),
        })
        .collect();
    only_method(&given, caller, ctx).or_else(|| {
        // `type Target = T;`
        let is_opaque = reached.iter().any(|found| found.name() == GLOB);
        is_opaque.then(|| only_value_method(method, caller, ctx))?
    })
}

/// The method the type `owner` declares: by its FQN, or by the path itself
/// for a type a macro declares; else in an `impl` block anchored at another
/// path of that type, which its file imports through a re-export.
fn declared_member(
    owner: Reached<'_>,
    method: &str,
    caller: &Caller<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let is_callable = |uuid: &Uuid| ctx.is_callable_from(uuid, caller.file);
    let member_of =
        |owner: &str| declared_as(&format!("{owner}::{method}"), is_callable, caller, ctx);
    // The FQNs of the types of that name whose blocks declare the method.
    let owners = |name: &str| -> Vec<&str> {
        let declared = ctx.class_member_index.get(&format!("{name}.{method}"));
        let mut owners: Vec<&str> = declared
            .into_iter()
            .flatten()
            .filter_map(|(fqn, _)| fqn.strip_suffix(method)?.strip_suffix("::"))
            .collect();
        owners.sort_unstable();
        owners
    };
    match owner {
        Reached::Known(found) => member_of(&found.fqn).or_else(|| {
            let mut elsewhere = owners(&found.name).into_iter();
            elsewhere.find_map(|owner| {
                let is_owner = owner != found.fqn
                    && caller.has(owner, ctx)
                    && (ctx.rust.types_named(owner).contains(&found)
                        || ctx.rust.is_implemented_in(owner, method, found));
                is_owner.then(|| member_of(owner))?
            })
        }),
        Reached::Other(path) => ctx.rust.written(path).find(member_of, owners),
    }
}

/// The method `methods` give the caller, when they are a single one.
fn only_method(
    methods: &[&TraitMethod],
    caller: &Caller<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let is_seen = |uuid: &Uuid| caller.sees(uuid, ctx);
    let declared = methods.iter();
    only_one(declared.filter_map(|method| declared_as(&method.fqn, is_seen, caller, ctx)))
}

/// The method called as `receiver.method()` in a file that does not tell the
/// type of `receiver`: that of the type it is named after, else the only one
/// a value may have.
fn called_on_value(
    method: &str,
    receiver: &str,
    caller: &Caller<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    // `$log` in the body of a macro.
    let receiver = receiver.trim_start_matches('$');
    called_on_namesake(method, receiver, caller, ctx).or_else(|| {
        // What a chain gives is less known than a variable.
        let is_variable = receiver.chars().all(|c| c.is_alphanumeric() || c == '_');
        is_variable.then(|| only_value_method(method, caller, ctx))?
    })
}

/// The method of the type the value `receiver` is named after: a variable, a
/// field or a getter (`index_state`, `self.repo`, `self.price_rules()`) is
/// often called as its type, `PriceRules`.
fn called_on_namesake(
    method: &str,
    receiver: &str,
    caller: &Caller<'_>,
    ctx: &ResolutionContext<'_>,
) -> Option<Uuid> {
    let value = receiver.rsplit(['.', ':']).next()?;
    let value = value.trim_end_matches("()").trim_end_matches("[]");
    let is_name = !value.is_empty() && value.chars().all(|c| c.is_alphanumeric() || c == '_');
    if !is_name || value == "self" {
        return None;
    }
    let name = snake_to_camel(value);
    let named = ctx.rust.types.get(&name).into_iter().flatten();
    let mut named: Vec<&RustType> = named
        .filter(|found| caller.may_use(Some(&found.fqn), found.is_test))
        .filter(|found| caller.has(&found.fqn, ctx))
        .collect();
    let is_of_package = |found: &&RustType| package_of(&found.fqn) == package_of(caller.fqn);
    if named.iter().any(is_of_package) {
        named.retain(is_of_package);
    }
    if named.is_empty() {
        // One a macro declares.
        let declared = ctx.class_member_index.get(&format!("{name}.{method}"))?;
        return only_one(declared.iter().map(|(_, uuid)| *uuid))
            .filter(|uuid| caller.sees(uuid, ctx))
            .filter(|uuid| ctx.fqn_of(uuid).is_none_or(|fqn| caller.has(fqn, ctx)));
    }
    let called = |named: &[&RustType]| {
        only_one(named.iter().filter_map(|found| {
            let types = [Cow::from(&found.fqn)];
            called_on_types(method, &types, caller, ctx)
        }))
    };
    let mut of_crate = named.clone();
    of_crate.retain(|found| crate_of(&found.fqn) == crate_of(caller.fqn));
    called(&of_crate).or_else(|| called(&named))
}

/// The method `name` a value of an unknown type has: the one the file of the
/// caller declares, else the only one of its name, public or not, but for the
/// names of the methods of std types. Not the caller itself, which often calls
/// the one of its name on what it wraps.
///
/// Each crate of a package may have one under the same FQN: that of the caller
/// is taken. One of a crate that the caller has nothing of is another method of
/// that name all the same, which says that the value may be of any type.
fn only_value_method(name: &str, caller: &Caller<'_>, ctx: &ResolutionContext<'_>) -> Option<Uuid> {
    if STD_METHODS.contains(&name) {
        return None;
    }
    let named = ctx.name_to_uuids.get(name)?.iter().copied();
    let methods: Vec<Uuid> = named
        .filter(|uuid| kind_is(uuid, &EntityKind::RustMethod, ctx))
        .filter(|uuid| !ctx.associated_functions.contains(uuid))
        .filter(|uuid| caller.is_compiled_with(uuid, ctx))
        .collect();
    let mut of_file = methods.clone();
    of_file.retain(|uuid| ctx.file_of(uuid) == Some(caller.file));
    let is_single = |methods: &&Vec<Uuid>| {
        let paths = methods
            .iter()
            .map(|uuid| fqn_of(uuid, ctx).map(within_package));
        paths.collect::<HashSet<_>>().len() == 1
    };
    let is_of_crate = |uuid: &Uuid| ctx.fqn_of(uuid).map(crate_of) == Some(crate_of(caller.fqn));
    let is_reached = |uuid: &&Uuid| {
        let fqn = fqn_of(uuid, ctx);
        fqn.is_some_and(|fqn| caller.reaches(fqn, name, ctx))
    };
    let found = [of_file, methods];
    let found = found.iter().find(is_single)?.iter().filter(is_reached);
    found
        .min_by_key(|uuid| !is_of_crate(uuid))
        .filter(|uuid| ctx.is_callable_from(uuid, caller.file))
        .filter(|uuid| ctx.fqn_of(uuid) != Some(caller.fqn))
        .copied()
}

#[cfg(test)]
mod tests {
    use super::super::resolve_reference_intents;
    use super::super::test_utils::mock_resolution_entity_with_kind;
    use crate::models::EntityKind::{
        CargoPackage, RustFunction, RustMethod, RustStruct, RustTrait, RustTypeAlias,
    };
    use crate::models::{EntityKind, ReferenceIntent, ResolutionEntity};

    /// The entity `fqn` of `src/<module>.rs`.
    fn entity(fqn: &str, kind: EntityKind) -> ResolutionEntity {
        let segments: Vec<&str> = fqn.split("::").collect();
        let file = format!("src/{}.rs", segments.get(1).unwrap_or(&"lib"));
        let name = segments[segments.len() - 1];
        mock_resolution_entity_with_kind(name, fqn, None, &file, kind)
    }

    /// The crate `qa`: two types declaring `len`, a trait with a default
    /// method, and its `impl` blocks.
    fn declared() -> Vec<ResolutionEntity> {
        let mut entities = vec![
            entity("qa", CargoPackage),
            entity("qa::pcm::Pcm", RustStruct),
            entity("qa::pcm::Pcm::len", RustMethod),
            entity("qa::pcm::Pcm::load", RustMethod),
            entity("qa::ring::Ring", RustStruct),
            entity("qa::ring::Ring::len", RustMethod),
            entity("qa::ring::Ring::only", RustMethod),
            entity("qa::ring::Shared", RustTypeAlias),
            entity("qa::store::Store", RustTrait),
            entity("qa::store::Store::describe", RustMethod),
            entity("qa::ext::Vec::shout", RustMethod),
            entity("qa::ext::str::cry", RustMethod),
            // A type no file declares, of a macro or of a build script.
            entity("qa::proto::Message::check", RustMethod),
            // Imported by the block through a re-export.
            entity("qa::prelude::Ring::drain", RustMethod),
        ];
        entities[0].rust_file.reexports = [
            "qa::prelude::Ring=qa::ring::Ring",
            "qa::prelude::*=qa::pcm",
            "qa::ring::Shared::&=qa::ring::Ring",
        ]
        .map(str::to_string)
        .into();
        // The trait `Shout` is declared by no file.
        entities[1].rust_file.trait_methods = [
            "=qa::prelude::*::Store|qa::store::Store for qa::pcm::Pcm",
            "qa::pcm::Pcm::load=qa::store::Store for qa::pcm::Pcm",
            "qa::store::Store::describe=qa::store::Store",
            "=ext::Shout for qa::?::Vec",
            "qa::ext::Vec::shout=ext::Shout for std::vec::Vec",
            "=ext::Shout for str",
            "qa::ext::str::cry=ext::Shout for str",
        ]
        .map(str::to_string)
        .into();
        entities
    }

    /// The FQN `src/app.rs`, importing `imported`, calls `method` of on a
    /// variable of the types `receiver_types`.
    fn called(receiver_types: &[&str], method: &str, imported: &[&str]) -> Option<String> {
        let mut entities = declared();
        let mut caller = entity("qa::app::caller", RustFunction);
        caller.rust_file.imported = imported.iter().map(|name| name.to_string()).collect();
        caller
            .reference_intents
            .push(ReferenceIntent::RustTypedCall {
                method: method.to_string(),
                receiver_types: receiver_types.iter().map(|path| path.to_string()).collect(),
                line: 1,
            });
        entities.push(caller);
        resolve_reference_intents(&mut entities);
        let relationships = &entities[entities.len() - 1].relationships;
        assert!(relationships.len() < 2);
        let target = relationships.first()?.0;
        let target = entities.iter().find(|e| e.uuid == target)?;
        Some(target.fqn.clone())
    }

    /// Issue #206: the written type decides, whatever other types declare.
    #[test]
    fn a_written_type_decides_the_method() {
        for (written, method, expected) in [
            ("qa::pcm::Pcm", "len", Some("qa::pcm::Pcm::len")),
            ("qa::ring::Ring", "len", Some("qa::ring::Ring::len")),
            // Through the re-exports of a module, or a glob import of it.
            ("qa::prelude::Ring", "len", Some("qa::ring::Ring::len")),
            ("qa::prelude::*::Pcm", "len", Some("qa::pcm::Pcm::len")),
            ("qa::?::Pcm", "len", Some("qa::pcm::Pcm::len")),
            // An `impl` block anchored at the re-export.
            ("qa::ring::Ring", "drain", Some("qa::prelude::Ring::drain")),
            (
                "qa::proto::Message",
                "check",
                Some("qa::proto::Message::check"),
            ),
            // The type declares no such method: another's is not called.
            ("qa::pcm::Pcm", "only", None),
            // Types outside the index.
            ("str", "len", None),
            ("qa::?::Vec", "only", None),
            ("std::collections::HashMap", "only", None),
            ("serde_json::Pcm", "len", None),
            // The type an alias names.
            ("qa::ring::Shared", "only", Some("qa::ring::Ring::only")),
            ("qa::ring::Shared", "len", Some("qa::ring::Ring::len")),
        ] {
            let found = called(&[written], method, &[]);
            assert_eq!(found.as_deref(), expected, "{written}.{method}()");
        }
        assert_eq!(called(&[], "only", &[]), None);
    }

    /// A trait gives its methods to the types it is implemented for, where it
    /// is in scope, and to the values known by it.
    #[test]
    fn a_trait_gives_its_methods() {
        let (pcm, store) = ("qa::pcm::Pcm", "qa::store::Store");
        let describe = Some("qa::store::Store::describe");
        for (written, method, imported, expected) in [
            (pcm, "describe", "Store", describe),
            (pcm, "describe", "*", describe),
            (pcm, "describe", "Other", None),
            ("qa::ring::Ring", "describe", "Store", None),
            (store, "describe", "", describe),
            (store, "load", "", Some("qa::pcm::Pcm::load")),
            (store, "only", "", None),
            ("qa::?::Vec", "shout", "Shout", Some("qa::ext::Vec::shout")),
            ("qa::?::Vec", "shout", "", None),
            ("qa::?::String", "cry", "Shout", Some("qa::ext::str::cry")),
            ("qa::?::Vec", "cry", "Shout", None),
        ] {
            let found = called(&[written], method, &[imported]);
            assert_eq!(found.as_deref(), expected, "{written}.{method}()");
        }
        // `T: Clone + Store`.
        let bounds = ["qa::?::Clone", store];
        assert_eq!(called(&bounds, "describe", &[]).as_deref(), describe);
    }
}
