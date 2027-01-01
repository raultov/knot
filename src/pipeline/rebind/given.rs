//! What a file gives the others from what they, or it, declare: a subtype,
//! another name of a function, everything another module exports. What it is
//! made of may change while the file itself does not.

use std::collections::BTreeSet;

use super::{Mentioned, identifiers, is_jvm, names_of_path, type_name};
use crate::models::value_types::names_told;
use crate::models::{EntityKind, ImportScope, LanguageFamily, ReferenceIntent, ResolutionEntity};
use crate::pipeline::ingest::{NpmPackage, is_below, relative_module, relative_start};
use crate::pipeline::parser::languages::javascript::{
    ANY_PART, DEFAULT_EXPORT, PARTS, WHOLE_MODULE, undeclared, written,
};
use crate::pipeline::parser::languages::rust::USED_AS;

/// The npm packages of a repository.
#[derive(Debug, Default)]
pub(super) struct Packages(pub(super) Vec<NpmPackage>);

impl Packages {
    /// The last segment of each path the module in `file` is imported with:
    /// the entry of a package is by the name of that too.
    pub(super) fn segments_of(&self, file: &str) -> BTreeSet<String> {
        let mut segments = BTreeSet::from([module_segment(file).to_string()]);
        let around = self.0.iter();
        let around = around.filter(|package| is_below(&package.directory, file));
        let Some(package) = around.max_by_key(|package| package.directory.len()) else {
            return segments;
        };
        let mut paths: Vec<String> = package.paths_of(file).collect();
        if file_stem(file) == "index" {
            paths.push(String::new());
        }
        segments.extend(paths.iter().map(|path| {
            let path = if path.is_empty() { &package.name } else { path };
            module_segment(path).to_string()
        }));
        segments
    }
}

fn file_stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.split('.').next().unwrap_or(name)
}

/// The last segment of a module path, without its extension: what an import
/// names it by. A directory stands for the module opening it (`index.js`,
/// `__init__.py`), and that of the root for itself.
pub(super) fn module_segment(path: &str) -> &str {
    let is_python = LanguageFamily::of_file(path) == Some(LanguageFamily::Python);
    let is_opening = |segment: &&str| match file_stem(segment) {
        "" => true,
        "index" => !is_python,
        "__init__" => is_python,
        _ => false,
    };
    let mut segments = path.rsplit('/');
    segments
        .find(|segment| !is_opening(segment))
        .map_or("index", |segment| {
            file_stem(segment.trim_start_matches(['@', '~', '#', '$']))
        })
}

/// The segment a JavaScript or TypeScript file, `importer`, names a module by
/// with `specifier`.
pub(super) fn segment_of_specifier(importer: &str, specifier: &str) -> String {
    match relative_module(importer, specifier) {
        Some(path) => module_segment(&path).to_string(),
        None => module_segment(specifier).to_string(),
    }
}

/// What a file gives others, and what that is made of.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Given {
    pub(super) what: Mentioned,
    pub(super) of: Mentioned,
}

impl Given {
    fn name(name: &str, of: Mentioned) -> Self {
        let mut what = Mentioned::default();
        what.names.insert(name.to_string());
        Self { what, of }
    }

    fn module(file: &str, packages: &Packages, of: Mentioned) -> Self {
        let what = Mentioned {
            modules: packages.segments_of(file),
            ..Mentioned::default()
        };
        Self { what, of }
    }

    /// The same for the values named after what is given in files of `family`:
    /// those of a type have other methods when those of its supertypes have
    /// (issue #313).
    fn for_values(&self, family: LanguageFamily) -> Self {
        let values = |known: &Mentioned| Mentioned {
            values: known.names.iter().map(|it| (family, it.clone())).collect(),
            ..Mentioned::default()
        };
        Self {
            what: values(&self.what),
            of: Mentioned {
                modules: self.of.modules.clone(),
                ..values(&self.of)
            },
        }
    }
}

/// What `entity` gives, itself or for its file: a type inherits from its
/// supertypes, a name stands for what another file declares.
pub(super) fn given_by(entity: &ResolutionEntity, packages: &Packages) -> Vec<Given> {
    let file = entity.file_path.as_str();
    let mut given = Vec::new();
    let gives = |of| match is_unnamed_export(&entity.name, file) {
        true => Given::module(file, packages, of),
        false => Given::name(type_name(entity), of),
    };
    let supertypes = supertypes_of(entity);
    if !supertypes.is_empty() {
        given.push(gives(supertypes));
    }
    let renamed = entity.rust_file.reexports.iter();
    given.extend(renamed.clone().filter_map(|fact| names_given(fact)));
    given.extend(renamed.filter_map(|fact| values_given(fact)));
    let names = entity.given_names.iter();
    let names = names.filter_map(|fact| fact.split_once('='));
    // What a file writes for a prototype is no name of another one.
    let names = names.filter(|(_, path)| written(path).is_none());
    given.extend(names.map(|(name, path)| taken_from(name, path, file, packages)));
    // `usage` is something else when `makeUsage` gives another type.
    given.extend(entity.value_types.iter().flat_map(|fact| {
        let told = fact.split_once('=').map_or("", |(_, told)| told);
        let of = Mentioned {
            names: identifiers(told).map(str::to_string).collect(),
            ..Mentioned::default()
        };
        let names = names_told(fact, &entity.name, is_jvm(file)).into_iter();
        names.map(move |name| Given::name(&name, of.clone()))
    }));
    if let Some(name) = entity.default_export.as_deref() {
        let of = Given::name(name, Mentioned::default()).what;
        given.push(Given::module(file, packages, of));
    }
    if let Some(module) = entity.alias_module_path.as_deref() {
        let mut of = Mentioned::default();
        of.modules.insert(segment_of_specifier(file, module));
        let original = entity.original_export_name.as_deref();
        let original = original.filter(|name| !matches!(*name, DEFAULT_EXPORT | WHOLE_MODULE));
        of.names.extend(original.map(str::to_string));
        given.push(gives(of));
    }
    // A Rust file tells which types are used as others.
    let family = LanguageFamily::of_file(file).filter(|it| *it != LanguageFamily::Rust);
    if let Some(family) = family {
        let of_names = given.iter().filter(|given| !given.what.names.is_empty());
        let of_values: Vec<Given> = of_names.map(|given| given.for_values(family)).collect();
        given.extend(of_values);
    }
    // In C++, a call on a value of no known type goes to the method that all
    // those of its name override: others do once a class has other supertypes.
    if let Some(class) = entity.enclosing_class.as_deref()
        && matches!(entity.kind, EntityKind::CppMethod | EntityKind::ObjcMethod)
    {
        let of = Given::name(class, Mentioned::default()).what;
        given.push(Given::name(&entity.name, of));
    }
    given
}

/// Whether what `file` declares as `name` is the default export of its module,
/// written without a name: others know it by the module alone.
pub(super) fn is_unnamed_export(name: &str, file: &str) -> bool {
    name == DEFAULT_EXPORT && LanguageFamily::of_file(file) == Some(LanguageFamily::JavaScript)
}

/// The name others call what a file gives as `given` by: `stop` for
/// `api.stop()`, `api` for `api.*`.
pub(super) fn called_as(given: &str) -> &str {
    let given = given.strip_suffix("()").unwrap_or(given);
    let given = given.strip_suffix(PARTS).unwrap_or(given);
    given.rsplit('.').next().unwrap_or(given)
}

/// What `file` gives as `name` by the `path` it imports, one of its
/// [`ResolutionEntity::given_names`].
fn taken_from(name: &str, path: &str, file: &str, packages: &Packages) -> Given {
    let mut of = Mentioned::default();
    // `open()=make`, `api.stop()=halt`, `api.find()=./users#findUser`,
    // `api.*=./users#make()`, `Child.*=<Phaser.Sprite>`
    let made_of = name.strip_suffix("()").or_else(|| name.strip_suffix(PARTS));
    if let Some(function) = made_of {
        let path = path.strip_suffix("()").unwrap_or(path);
        let (module, made) = path.rsplit_once('#').unzip();
        of.modules
            .extend(module.map(|module| segment_of_specifier(file, module)));
        let made = made.unwrap_or(path);
        let made = undeclared(made).unwrap_or(made).split('.');
        let is_name = |name: &&str| !matches!(*name, DEFAULT_EXPORT | ANY_PART | WHOLE_MODULE | "");
        of.names.extend(made.filter(is_name).map(str::to_string));
        return Given::name(called_as(function), of);
    }
    if LanguageFamily::of_file(file) == Some(LanguageFamily::Python) {
        let mut last = last_segments(path, file).into_iter();
        if name == WHOLE_MODULE {
            of.modules.extend(last.next());
        } else {
            of.names.extend(last.next());
            of.modules
                .extend(of.names.iter().cloned().chain(last.next()));
        }
    } else {
        of.modules.insert(segment_of_specifier(file, path));
    }
    if matches!(name, WHOLE_MODULE | DEFAULT_EXPORT) {
        Given::module(file, packages, of)
    } else {
        Given::name(name, of)
    }
}

/// The last segment of `path`, one that a Python `file` imports, and the one
/// before it: what a module has may be a module too. A relative path starts at
/// the package it is written from.
fn last_segments(path: &str, file: &str) -> Vec<String> {
    let (directory, path) = relative_start(file, path).unwrap_or((String::new(), path));
    let around = directory.rsplit('/').next();
    let path = around.into_iter().chain(path.split('.'));
    let last = path.rev().filter(|segment| !segment.is_empty());
    last.take(2).map(str::to_string).collect()
}

/// What a Rust file gives another name to by `fact`, one of its re-exports:
/// `Shop` with `Store` for `qa::Shop=qa::store::Store`, and `Reel`, whose
/// values are used as those of `Tape`, for `qa::Reel::&=qa::Tape`.
fn names_given(fact: &str) -> Option<Given> {
    let (path, targets) = fact.split_once('=')?;
    let name = names_of_path(path)
        .next()
        .filter(|_| !path.ends_with("::*"))?;
    let targets = names_of_path(targets).filter(|target| *target != name);
    let of = Mentioned {
        names: targets.map(str::to_string).collect(),
        ..Mentioned::default()
    };
    (!of.names.is_empty()).then(|| Given::name(name, of))
}

/// What a trait given to `Tape` changes for the values of `Reel`, which are
/// used as its own, for `qa::Reel::&=qa::Tape` (issue #308).
fn values_given(fact: &str) -> Option<Given> {
    let names = names_given(fact).filter(|_| fact.contains(USED_AS))?;
    Some(names.for_values(LanguageFamily::Rust))
}

/// The simple names of the supertypes `entity` is written with, those they
/// have where they are declared included, and the modules it takes them from.
/// None for a Rust type: no call binds through the traits it implements.
pub(super) fn supertypes_of(entity: &ResolutionEntity) -> Mentioned {
    let file = entity.file_path.as_str();
    let intents = entity.reference_intents.iter();
    let written = intents
        .filter(|_| !file.ends_with(".rs"))
        .filter_map(supertype_path);
    let mut supertypes = Mentioned::default();
    for path in written {
        let name = path.rsplit(['.', ':']).next().unwrap_or(path);
        if let Some(scope) = entity.import_scope.as_deref() {
            supertypes.modules.extend(modules_giving(path, scope, file));
            supertypes.names.extend(imported_as(scope, name));
        }
        supertypes.names.insert(name.to_string());
    }
    supertypes
}

/// The modules that `file`, which has the imports `scope`, takes what it writes
/// as `path` from: what one gives under that name may be what another declares.
fn modules_giving(path: &str, scope: &ImportScope, file: &str) -> Vec<String> {
    let (root, rest) = path.split_once('.').unwrap_or((path, ""));
    let sources = scope.module_sources_of(root);
    if LanguageFamily::of_file(file) == Some(LanguageFamily::Python) {
        let sources = sources.map(|source| format!("{source}.{rest}"));
        sources
            .flat_map(|source| last_segments(&source, file))
            .collect()
    } else {
        sources
            .map(|source| segment_of_specifier(file, source))
            .collect()
    }
}

/// The simple name of what a file with the imports `scope` calls `name`, when
/// they give it another one.
fn imported_as(scope: &ImportScope, name: &str) -> Option<String> {
    let path = match scope.imported_name_of(name) {
        Some(DEFAULT_EXPORT | WHOLE_MODULE) => return None,
        Some(original) => original,
        // A specifier of JavaScript is no dotted path.
        None => scope.imported(name).or_else(|| {
            let mut paths = scope.module_sources_of(name);
            paths.find(|path| !path.contains('/'))
        })?,
    };
    let original = path.rsplit('.').next().unwrap_or(path);
    (original != name && !original.is_empty()).then(|| original.to_string())
}

/// The path of the supertype `intent` names, if it names one, without what its
/// type parameters stand for.
fn supertype_path(intent: &ReferenceIntent) -> Option<&str> {
    let (ReferenceIntent::Extends { parent: name, .. }
    | ReferenceIntent::Implements {
        interface: name, ..
    }) = intent
    else {
        return None;
    };
    name.split(['<', '[', '(']).next()
}
