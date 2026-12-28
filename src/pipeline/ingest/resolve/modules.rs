//! What a name of a JavaScript, TypeScript or Python file stands for. The
//! FQNs of these languages hold no module, so that `open` or `Repo.find` may
//! be declared by many files: the imports of the file tell which one it names.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use super::aliases::collapse_alias_cycles;
use super::calls::CallerScope;
use super::locals::LocalDeclarations;
use super::module_paths::{
    NpmPackage, RepositoryModules, Specified, imported_package, is_below, module_files,
};
use super::named_types::scopes_around;
use super::python_modules::{PythonModules, relative_start};
use crate::db::graph::StoredEntity;
use crate::models::{EntityKind, ImportScope, LanguageFamily, ReferenceIntent, ResolutionEntity};
use crate::pipeline::parser::languages::javascript::{
    ANY_PART, DEFAULT_EXPORT, PARTS, WHOLE_MODULE, undeclared, written,
};

/// How many modules are followed to the one exporting the default export of
/// another.
const MAX_DEFAULTS: usize = 8;

/// What a name, or a path starting with one, stands for in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Denoted {
    /// What a file of the repository declares.
    Declared(Uuid),
    /// A module of the repository: one of these.
    Module(Vec<Module>),
    /// Something of a package, of the language or of its platform.
    Foreign,
    /// A name these modules of the repository, one of which it is imported
    /// from, do not declare. None for a module that is not indexed.
    Missing(Vec<Module>),
    /// Something imported from a module the repository does not tell.
    Unknown,
    /// A name the file neither declares nor imports.
    Undeclared,
}

/// A name looked for from module to module.
struct Search {
    used: Used,
    /// The names looked for so far, each in a file: two modules may give each
    /// other's.
    seen: HashSet<(String, String)>,
}

impl Search {
    fn new(used: Used) -> Self {
        Self {
            used,
            seen: HashSet::new(),
        }
    }
}

/// What a path stands for, and the names after those that tell it: the
/// fields read from a value, or from a class.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Followed<'p> {
    pub(super) denoted: Denoted,
    pub(super) rest: Vec<&'p str>,
}

/// What an import of Python names, by its dotted path.
#[derive(Debug, Clone, Copy)]
enum PythonPath<'p> {
    /// What a module has: `.db.open` in `from .db import open`.
    Name(&'p str),
    /// A module: `.db` in `from .db import *`.
    Module(&'p str),
}

/// A module of the repository, or a TypeScript namespace of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Module {
    /// Its file, `None` for a directory.
    file: Option<String>,
    /// The directory of its name, whose modules it may export the names of.
    directory: String,
    /// The path of the namespace, empty for the module itself.
    namespace: String,
}

impl Module {
    /// The path `name` is declared under in the file of the module.
    fn path_of(&self, name: &str) -> String {
        if self.namespace.is_empty() {
            name.to_string()
        } else {
            format!("{}.{name}", self.namespace)
        }
    }

    /// Its file, unless it is a namespace.
    pub(super) fn whole_file(&self) -> Option<&str> {
        self.file.as_deref().filter(|_| self.namespace.is_empty())
    }
}

/// Where a file declares a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// In the module: other files may import it.
    Module,
    /// In a namespace, known by its path too.
    Namespace,
    /// In an object (`{ open() {} }`).
    Object,
    Class,
    /// In a function ([`LocalDeclarations`]).
    Function,
}

/// What an object, or the prototype of a function, is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    /// The members written in the object.
    Written,
    /// Those of a declaration: `{ ...base }`.
    Of(Uuid),
    /// Those of what a function returns: `{ ...make() }`.
    ResultOf(Uuid),
    /// Those of something of a package.
    Foreign,
    /// Those of something of the platform, which no repository declares.
    Platform,
    /// Those of what the repository does not tell.
    Unknown,
}

/// What a name is used as: a file may declare one name twice, as a type and
/// as a value (`interface Repo {}` and `const Repo = …`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Used {
    AsType,
    Called,
    Read,
}

/// What a declaration is for those using its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    Class,
    /// An interface or an enum.
    Type,
    Function,
    Value,
}

impl Sort {
    /// `None` for what no code names: an HTML id, an endpoint.
    fn of(kind: Option<&EntityKind>) -> Option<Self> {
        match kind {
            Some(EntityKind::Class | EntityKind::PythonClass) => Some(Self::Class),
            Some(EntityKind::Interface | EntityKind::Enum) => Some(Self::Type),
            Some(
                EntityKind::Function
                | EntityKind::Method
                | EntityKind::PythonFunction
                | EntityKind::PythonMethod,
            )
            | None => Some(Self::Function),
            Some(EntityKind::Constant | EntityKind::PythonConstant) => Some(Self::Value),
            Some(_) => None,
        }
    }

    /// The place of this sort among those a name used as `used` may be.
    fn rank(self, used: Used) -> usize {
        let order = match used {
            Used::AsType => [Self::Class, Self::Type, Self::Value, Self::Function],
            Used::Called => [Self::Function, Self::Class, Self::Value, Self::Type],
            Used::Read => [Self::Class, Self::Function, Self::Value, Self::Type],
        };
        order
            .iter()
            .position(|sort| *sort == self)
            .unwrap_or(order.len())
    }
}

/// A declaration of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Declaration {
    uuid: Uuid,
    line: usize,
    /// The lines of the block it is seen in, when a function declares it.
    block: Option<(usize, usize)>,
    place: Place,
    sort: Sort,
}

/// An entity as this index reads it, of the batch or of the graph.
struct Indexed<'a> {
    uuid: Uuid,
    name: &'a str,
    file_path: &'a str,
    line: usize,
    end_line: usize,
    scope_lines: Option<(usize, usize)>,
    kind: Option<&'a EntityKind>,
    in_class: bool,
    default_export: Option<&'a str>,
    alias_module_path: Option<&'a str>,
    original_export_name: Option<&'a str>,
    given_names: &'a [String],
    fqn: &'a str,
}

/// The names the files of a repository declare, and the modules these are.
#[derive(Debug, Default)]
pub(crate) struct ModuleIndex {
    /// The declarations of each file by name, in order, those of a namespace
    /// by their path too.
    by_file: HashMap<String, HashMap<String, Vec<Declaration>>>,
    /// What each file declares for others to import, by name or path.
    by_name: HashMap<String, Vec<(String, Declaration)>>,
    /// The paths of the namespaces of each file.
    namespaces: HashMap<String, HashSet<String>>,
    /// The files declaring each namespace, in order.
    namespace_files: HashMap<String, Vec<String>>,
    /// The declaration each module exports by default, if known.
    defaults: HashMap<String, Uuid>,
    /// What each file gives that others declare, by name
    /// ([`crate::models::ParsedEntity::given_names`]).
    given: HashMap<String, Vec<(String, String)>>,
    /// What the objects of each file, and the prototypes of its functions, are
    /// made of, by the name of these.
    parts: HashMap<String, HashMap<String, Vec<String>>>,
    /// The entities standing for what another module declares, with it.
    pub(super) aliases: HashMap<Uuid, Uuid>,
    /// The first and the last line of the functions, and of the values, which
    /// a function may be written in.
    lines: HashMap<Uuid, (usize, usize)>,
    /// Those standing for a module itself.
    whole_modules: HashMap<Uuid, Vec<Module>>,
    /// The Python classes of each file declared from what it imports under
    /// their own name (`class User(User)`), which they stand for from there on.
    renewed: HashMap<String, HashSet<String>>,
    /// What the functions declare, those of the languages without modules
    /// included.
    pub(super) locals: LocalDeclarations,
    javascript: RepositoryModules,
    python: PythonModules,
}

/// Whether the FQNs of the file at `path` hold no module.
pub(super) fn is_of_modules(path: &str) -> bool {
    matches!(
        LanguageFamily::of_file(path),
        Some(LanguageFamily::JavaScript | LanguageFamily::Python)
    )
}

/// Whether `class` extends what bears its own name before it does.
fn is_made_from_its_name(class: &ResolutionEntity) -> bool {
    let intents = class.reference_intents.iter();
    intents
        .filter_map(|intent| match intent {
            ReferenceIntent::Extends { parent, .. } => Some(parent),
            _ => None,
        })
        .any(|parent| *parent == class.name)
}

impl ModuleIndex {
    /// The index of a repository: `stored` are its entities outside the
    /// batch, `kinds` their kinds, and `order` the place of each in
    /// declaration order.
    pub(super) fn build(
        entities: &[ResolutionEntity],
        stored: &HashMap<Uuid, StoredEntity>,
        kinds: &HashMap<Uuid, EntityKind>,
        order: &HashMap<Uuid, usize>,
    ) -> Self {
        let batch: HashSet<Uuid> = entities.iter().map(|e| e.uuid).collect();
        let mut indexed: Vec<Indexed<'_>> = stored
            .iter()
            .filter(|(uuid, _)| !batch.contains(uuid))
            .map(|(uuid, e)| Indexed {
                uuid: *uuid,
                name: &e.name,
                file_path: &e.file_path,
                line: e.start_line,
                end_line: e.end_line,
                scope_lines: e.scope_lines,
                kind: kinds.get(uuid),
                in_class: e.in_class,
                default_export: e.default_export.as_deref(),
                alias_module_path: e.alias_module_path.as_deref(),
                original_export_name: e.original_export_name.as_deref(),
                given_names: &e.given_names,
                fqn: &e.fqn,
            })
            .chain(entities.iter().map(|e| Indexed {
                uuid: e.uuid,
                name: &e.name,
                file_path: &e.file_path,
                line: e.start_line,
                end_line: e.end_line,
                scope_lines: e.scope_lines,
                kind: Some(&e.kind),
                in_class: e.enclosing_class.is_some(),
                default_export: e.default_export.as_deref(),
                alias_module_path: e.alias_module_path.as_deref(),
                original_export_name: e.original_export_name.as_deref(),
                given_names: &e.given_names,
                fqn: &e.fqn,
            }))
            .collect();
        indexed.sort_by_key(|e| order.get(&e.uuid).copied().unwrap_or(usize::MAX));
        let mut index = Self::of(&indexed);
        index.locals.add_types(entities);
        let classes = entities
            .iter()
            .filter(|e| e.kind == EntityKind::PythonClass);
        for class in classes.filter(|class| is_made_from_its_name(class)) {
            let of_file = index.renewed.entry(class.file_path.clone()).or_default();
            of_file.insert(class.name.clone());
        }
        index
    }

    fn of(indexed: &[Indexed<'_>]) -> Self {
        let of_kind = |kind: EntityKind| indexed.iter().filter(move |e| e.kind == Some(&kind));
        let packages = of_kind(EntityKind::ProjectIdentity)
            .filter_map(|e| NpmPackage::of(e.fqn, e.file_path, e.given_names));
        let dependencies = of_kind(EntityKind::BuildDependency);
        let dependencies = dependencies.filter_map(|e| imported_package(e.fqn, e.given_names));
        let files = || indexed.iter().map(|e| e.file_path);
        let mut index = Self {
            javascript: RepositoryModules::of(files(), packages, dependencies),
            python: PythonModules::of(files()),
            ..Self::default()
        };
        for e in indexed {
            if let Some(block) = e.scope_lines {
                index.locals.add(e.uuid, e.name, e.file_path, block);
            }
        }
        let of_modules = || indexed.iter().filter(|e| is_of_modules(e.file_path));
        for e in of_modules() {
            index.add(e);
        }
        for e in of_modules() {
            if let Some(name) = e.default_export
                && let Some(uuid) = index.given_by(e.file_path, name, Used::Called)
            {
                index.defaults.insert(e.file_path.to_string(), uuid);
            }
        }
        for e in of_modules() {
            if let Some(module) = e.alias_module_path {
                index.add_alias(e, module);
            }
        }
        collapse_alias_cycles(&mut index.aliases);
        index
    }

    fn add(&mut self, e: &Indexed<'_>) {
        let of_file = self.by_file.entry(e.file_path.to_string()).or_default();
        let given = e.given_names.iter();
        for (name, path) in given.filter_map(|given| given.split_once('=')) {
            let (file, path) = (e.file_path.to_string(), path.to_string());
            if let Some(object) = name.strip_suffix(PARTS) {
                let of_file = self.parts.entry(file).or_default();
                of_file.entry(object.to_string()).or_default().push(path);
            } else {
                let of_file = self.given.entry(file).or_default();
                of_file.push((name.to_string(), path));
            }
        }
        let Some(sort) = Sort::of(e.kind) else {
            return;
        };
        let namespace = e
            .fqn
            .strip_suffix(e.name)
            .and_then(|scope| scope.strip_suffix('.'));
        let place = match e.kind {
            _ if e.scope_lines.is_some() => Place::Function,
            _ if e.in_class => Place::Class,
            Some(EntityKind::Method) => Place::Object,
            _ if namespace.is_some() => Place::Namespace,
            _ => Place::Module,
        };
        let declaration = Declaration {
            uuid: e.uuid,
            line: e.line,
            block: e.scope_lines,
            place,
            sort,
        };
        if matches!(sort, Sort::Function | Sort::Value) {
            self.lines.insert(e.uuid, (e.line, e.end_line));
        }
        let named = of_file.entry(e.name.to_string()).or_default();
        named.push(declaration);
        let exported = match place {
            Place::Module => e.name,
            Place::Namespace => e.fqn,
            Place::Object | Place::Class | Place::Function => return,
        };
        let declaration = Declaration {
            place: Place::Module,
            ..declaration
        };
        if place == Place::Namespace {
            let named = of_file.entry(e.fqn.to_string()).or_default();
            named.push(declaration);
            for path in scopes_around(namespace) {
                let of_file = self.namespaces.entry(e.file_path.to_string()).or_default();
                if of_file.insert(path.to_string()) {
                    let files = self.namespace_files.entry(path.to_string()).or_default();
                    files.push(e.file_path.to_string());
                }
            }
        } else if e.name == DEFAULT_EXPORT {
            // TypeScript's anonymous default export is indexed as `default`.
            let defaults = &mut self.defaults;
            defaults.entry(e.file_path.to_string()).or_insert(e.uuid);
        }
        let named = self.by_name.entry(exported.to_string()).or_default();
        named.push((e.file_path.to_string(), declaration));
    }

    fn add_alias(&mut self, e: &Indexed<'_>, specifier: &str) {
        let Specified::Modules(paths) = self.javascript.named(e.file_path, specifier) else {
            return;
        };
        let modules = self.at(&paths);
        let exported = |name: &str| self.exported(&modules, name, Used::Called);
        let target = match e.original_export_name {
            Some(WHOLE_MODULE) => {
                self.whole_modules.insert(e.uuid, modules);
                return;
            }
            Some(DEFAULT_EXPORT) => self.default_of(&modules).or_else(|| exported(e.name)),
            Some(name) => exported(name),
            None => exported(e.name).or_else(|| self.default_of(&modules)),
        };
        if let Some(target) = target.filter(|target| *target != e.uuid) {
            self.aliases.insert(e.uuid, target);
        } else if target.is_none() {
            let name = e
                .original_export_name
                .filter(|name| *name != DEFAULT_EXPORT);
            let namespaces = self.namespaces_in(&modules, name.unwrap_or(e.name));
            if !namespaces.is_empty() {
                self.whole_modules.insert(e.uuid, namespaces);
            }
        }
    }

    /// The modules at `paths`, without extension.
    fn at(&self, paths: &[String]) -> Vec<Module> {
        paths
            .iter()
            .map(|path| Module {
                file: module_files(path)
                    .into_iter()
                    .find(|file| self.by_file.contains_key(file)),
                directory: match path.strip_suffix("index") {
                    Some(directory) if directory.is_empty() || directory.ends_with('/') => {
                        directory.trim_end_matches('/').to_string()
                    }
                    _ => path.clone(),
                },
                namespace: String::new(),
            })
            .collect()
    }

    /// The namespace `path` of `file`, if it has one.
    fn namespace(&self, file: &str, path: &str) -> Option<Module> {
        let is_declared = self.namespaces.get(file)?.contains(path);
        is_declared.then(|| Module {
            file: Some(file.to_string()),
            directory: String::new(),
            namespace: path.to_string(),
        })
    }

    /// The namespaces `modules` export as `name`: those of their files, else
    /// the only one of their directories.
    fn namespaces_in(&self, modules: &[Module], name: &str) -> Vec<Module> {
        let own: Vec<Module> = modules
            .iter()
            .filter_map(|module| self.namespace(module.file.as_deref()?, &module.path_of(name)))
            .collect();
        if !own.is_empty() {
            return own;
        }
        let is_exported = |file: &&String| {
            let mut whole = modules.iter().filter(|module| module.namespace.is_empty());
            whole.any(|module| is_below(&module.directory, file))
        };
        let files = self.namespace_files.get(name).into_iter().flatten();
        let mut below = files.filter(is_exported);
        match (below.next(), below.next()) {
            (Some(file), None) => self.namespace(file, name).into_iter().collect(),
            _ => Vec::new(),
        }
    }

    /// What `file` declares as `name` for others to import, or in a namespace
    /// under the path `name`, best used as `used`.
    fn declared_in(&self, file: &str, name: &str, used: Used) -> Option<Uuid> {
        let named = self.by_file.get(file)?.get(name)?;
        named
            .iter()
            .filter(|declared| declared.place == Place::Module)
            .min_by_key(|declared| declared.sort.rank(used))
            .map(|declared| declared.uuid)
    }

    /// [`Self::declared_in`], or else the only one of that name a function of
    /// `file` declares, which may hand it over: `define(() => { function
    /// open() {} return { open }; })`.
    fn given_by(&self, file: &str, name: &str, used: Used) -> Option<Uuid> {
        self.declared_in(file, name, used).or_else(|| {
            let named = self.by_file.get(file)?.get(name)?.iter();
            let mut locals = named.filter(|declared| declared.place == Place::Function);
            let only = locals.next()?;
            locals.next().is_none().then_some(only.uuid)
        })
    }

    /// The entity one of `modules` exports as `name`.
    pub(super) fn exported(&self, modules: &[Module], name: &str, used: Used) -> Option<Uuid> {
        match self.found_in(modules, name, &mut Search::new(used))? {
            Denoted::Declared(uuid) => Some(uuid),
            _ => None,
        }
    }

    /// What one of `modules` exports as `name`: what its file declares, else
    /// what it has from another module, else what the only file declaring it
    /// in its directory does, whose modules a barrel exports the names of.
    fn found_in(&self, modules: &[Module], name: &str, search: &mut Search) -> Option<Denoted> {
        let used = search.used;
        let mut declared = modules.iter().filter_map(|module| {
            self.given_by(module.file.as_deref()?, &module.path_of(name), used)
        });
        if let Some(uuid) = declared.next() {
            return Some(Denoted::Declared(uuid));
        }
        self.taken_from_others(modules, name, search).or_else(|| {
            self.declared_below(modules, name, used)
                .map(Denoted::Declared)
        })
    }

    /// What the files of `modules` have as `name` from another module.
    fn taken_from_others(
        &self,
        modules: &[Module],
        name: &str,
        search: &mut Search,
    ) -> Option<Denoted> {
        let mut found: Option<Denoted> = None;
        for file in modules.iter().filter_map(Module::whole_file) {
            let Some(given) = self.given.get(file) else {
                continue;
            };
            if !search.seen.insert((file.to_string(), name.to_string())) {
                continue;
            }
            let named = given.iter().filter(|(given, _)| given == name);
            let whole = given.iter().filter(|(given, _)| given == WHOLE_MODULE);
            let named = named.map(|(_, path)| self.at_path(path, None, file, search));
            let mut named = named.collect::<Vec<Denoted>>();
            for (_, path) in whole {
                let taken = self.at_path(path, Some(name), file, search);
                if matches!(taken, Denoted::Declared(_) | Denoted::Module(_)) {
                    named.push(taken);
                    break;
                }
            }
            let best = named.into_iter().chain(found.take());
            found = best.min_by_key(certainty);
        }
        found
    }

    /// What `path` stands for in `file`, a module, or what `member` is in it.
    fn at_path(
        &self,
        path: &str,
        member: Option<&str>,
        file: &str,
        search: &mut Search,
    ) -> Denoted {
        if LanguageFamily::of_file(file) == Some(LanguageFamily::Python) {
            let (path, names) = match member {
                Some(member) => (PythonPath::Module(path), vec![member]),
                None => (PythonPath::Name(path), Vec::new()),
            };
            return self.python_path(path, file, &names, search).denoted;
        }
        match (self.specified(file, path), member) {
            (Denoted::Module(modules), Some(member)) => {
                self.member_of_modules(&modules, member, search)
            }
            (denoted, _) => denoted,
        }
    }

    /// What `specifier` names in `file`, one of JavaScript or TypeScript.
    fn specified(&self, file: &str, specifier: &str) -> Denoted {
        match self.javascript.named(file, specifier) {
            Specified::Package => Denoted::Foreign,
            Specified::Unknown => Denoted::Unknown,
            Specified::Modules(paths) => Denoted::Module(self.at(&paths)),
        }
    }

    /// What the only file declaring `name` in the directory of one of
    /// `modules` declares.
    fn declared_below(&self, modules: &[Module], name: &str, used: Used) -> Option<Uuid> {
        let mut found: Option<Uuid> = None;
        for (file, _) in self.by_name.get(name)? {
            let is_below =
                |module: &Module| module.namespace.is_empty() && is_below(&module.directory, file);
            if !modules.iter().any(is_below) {
                continue;
            }
            let uuid = self.declared_in(file, name, used)?;
            let uuid = self.aliases.get(&uuid).copied().unwrap_or(uuid);
            if found.is_some_and(|other| other != uuid) {
                return None;
            }
            found = Some(uuid);
        }
        found
    }

    /// The only file-level declaration of `name` in the scripts of the
    /// repository, or the one of that path in a namespace, for a script whose
    /// names are those of every script loaded beside it.
    pub(super) fn global(&self, name: &str) -> Option<Uuid> {
        let mut declared = self.in_scripts(name);
        let only = declared.next()?;
        declared.next().is_none().then_some(only.uuid)
    }

    /// What the files of JavaScript and TypeScript declare as `name`.
    fn in_scripts(&self, name: &str) -> impl Iterator<Item = &Declaration> {
        let declared = self.by_name.get(name).into_iter().flatten();
        declared
            .filter(|(file, _)| LanguageFamily::of_file(file) == Some(LanguageFamily::JavaScript))
            .map(|(_, declared)| declared)
    }

    /// The declaration of `name` every module sees without importing it: the
    /// only one of the declaration files (`globals.d.ts`).
    pub(super) fn ambient(&self, name: &str) -> Option<Uuid> {
        let declared = self.by_name.get(name)?.iter();
        let mut ambient = declared.filter(|(file, _)| file.ends_with(".d.ts"));
        let (_, only) = ambient.next()?;
        ambient.next().is_none().then_some(only.uuid)
    }

    fn default_of(&self, modules: &[Module]) -> Option<Uuid> {
        let mut modules = modules.to_vec();
        // `module.exports = require('./db')` may be written more than once.
        for _ in 0..MAX_DEFAULTS {
            let files: Vec<&str> = modules.iter().filter_map(Module::whole_file).collect();
            let default = files.iter().find_map(|file| self.defaults.get(*file));
            if default.is_some() {
                return default.copied();
            }
            let taken = files.iter().find_map(|file| {
                let mut given = self.given.get(*file)?.iter();
                let (_, path) = given.find(|(name, _)| name == DEFAULT_EXPORT)?;
                Some(self.at_path(path, None, file, &mut Search::new(Used::Called)))
            });
            let Some(Denoted::Module(of_default)) = taken else {
                return None;
            };
            modules = of_default;
        }
        None
    }

    /// Whether `file`, whose imports are `scope`, imports the module `other`.
    pub(super) fn imports(&self, file: &str, scope: &ImportScope, other: &str) -> bool {
        scope.module_sources.iter().any(|(_, specifier)| {
            let Denoted::Module(modules) = self.specified(file, specifier) else {
                return false;
            };
            modules
                .iter()
                .any(|module| module.file.as_deref() == Some(other))
        })
    }

    /// What the entity `uuid` stands for: itself, unless another module
    /// declares it.
    fn stands_for(&self, uuid: Uuid) -> Denoted {
        let uuid = self.aliases.get(&uuid).copied().unwrap_or(uuid);
        match self.whole_modules.get(&uuid) {
            Some(modules) => Denoted::Module(modules.clone()),
            None => Denoted::Declared(uuid),
        }
    }

    /// The function or the class `file` declares as `name`.
    fn own_function(&self, file: &str, name: &str) -> Option<Uuid> {
        let mut named = self.by_file.get(file)?.get(name)?.iter();
        let is_function = |declared: &&Declaration| {
            declared.place == Place::Module && matches!(declared.sort, Sort::Function | Sort::Class)
        };
        named.find(is_function).map(|declared| declared.uuid)
    }

    /// What `file` declares under `path`: an entity, or a namespace.
    fn own(&self, file: &str, path: &str, used: Used) -> Option<Denoted> {
        if let Some(uuid) = self.declared_in(file, path, used) {
            return Some(self.stands_for(uuid));
        }
        self.namespace(file, path)
            .map(|namespace| Denoted::Module(vec![namespace]))
    }

    /// What the namespaces around `caller` declare as `name`, the innermost
    /// first.
    fn in_namespaces_around(
        &self,
        name: &str,
        caller: &CallerScope<'_>,
        used: Used,
    ) -> Option<Denoted> {
        let namespaces = self.namespaces.get(caller.file_path)?;
        scopes_around(Some(caller.fqn))
            .filter(|scope| namespaces.contains(*scope))
            .find_map(|scope| self.own(caller.file_path, &format!("{scope}.{name}"), used))
    }

    /// What `path`, dotted, stands for where `caller` is, in a file whose
    /// imports are `scope`.
    pub(super) fn denoted<'p>(
        &'p self,
        path: &'p str,
        caller: &CallerScope<'_>,
        scope: &'p ImportScope,
        used: Used,
    ) -> Followed<'p> {
        let file = caller.file_path;
        let mut names: Vec<&str> = path.split('.').collect();
        let name = names.remove(0);
        let search = &mut Search::new(used);
        if let Some(local) = self.locals.seen_by(caller, name).first() {
            return self.follow(self.stands_for(*local), &names, search);
        }
        if let Some(found) = self.in_namespaces_around(name, caller, used) {
            return self.follow(found, &names, search);
        }
        let is_python = LanguageFamily::of_file(file) == Some(LanguageFamily::Python);
        let is_renewed = self
            .renewed
            .get(file)
            .is_some_and(|names| names.contains(name));
        if is_renewed
            && caller.fqn != name
            && let Some(found) = self.own(file, name, used)
        {
            return self.follow(found, &names, search);
        }
        let original = scope.imported_name_of(name);
        let imported = scope.module_sources_of(name).map(|source| {
            let search = &mut Search::new(used);
            if is_python {
                self.python_path(PythonPath::Name(source), file, &names, search)
            } else {
                let imported = match self.specified(file, source) {
                    Denoted::Module(modules) => self.imported(modules, name, original, search),
                    denoted => denoted,
                };
                self.follow(imported, &names, search)
            }
        });
        if let Some(best) = imported.min_by_key(|followed| certainty(&followed.denoted)) {
            // `try: from fast import load`, `except ImportError: def load(): …`
            let is_foreign = is_python && matches!(best.denoted, Denoted::Foreign);
            return match self.own_function(file, name).filter(|_| is_foreign) {
                Some(own) => self.follow(Denoted::Declared(own), &names, search),
                None => best,
            };
        }
        if let Some(found) = self.own(file, name, used) {
            return self.follow(found, &names, search);
        }
        let wildcards = scope.wildcards.iter().filter(|_| is_python);
        let path: Vec<&str> = path.split('.').collect();
        wildcards
            .map(|module| {
                let module = PythonPath::Module(module);
                self.python_path(module, file, &path, &mut Search::new(used))
            })
            .find(|followed| matches!(followed.denoted, Denoted::Declared(_)))
            .unwrap_or(Followed {
                denoted: Denoted::Undeclared,
                rest: names,
            })
    }

    /// What is imported as `name` from one of `modules`, `original` being the
    /// name it has there when it is another.
    fn imported(
        &self,
        modules: Vec<Module>,
        name: &str,
        original: Option<&str>,
        search: &mut Search,
    ) -> Denoted {
        let (default, name) = match original {
            Some(WHOLE_MODULE) => return Denoted::Module(modules),
            Some(DEFAULT_EXPORT) => (self.default_of(&modules), name),
            original => (None, original.unwrap_or(name)),
        };
        match default {
            Some(uuid) => self.stands_for(uuid),
            None => self.member_of_modules(&modules, name, search),
        }
    }

    /// What the path of an import of `file`, a Python one, and the `names` read
    /// from it stand for: the longest module it starts with, then what that
    /// has. A relative one tells which it is, and what comes after.
    fn python_path<'p>(
        &self,
        path: PythonPath<'p>,
        file: &str,
        names: &[&'p str],
        search: &mut Search,
    ) -> Followed<'p> {
        let is_module = matches!(path, PythonPath::Module(_));
        let (PythonPath::Name(path) | PythonPath::Module(path)) = path;
        let foreign = Followed {
            denoted: Denoted::Foreign,
            rest: Vec::new(),
        };
        if path.starts_with('.') {
            let Some((directory, path)) = relative_start(file, path) else {
                return foreign;
            };
            let mut modules: Vec<&str> = path.split('.').filter(|name| !name.is_empty()).collect();
            let imported = if is_module { None } else { modules.pop() };
            let all: Vec<&str> = imported.into_iter().chain(names.iter().copied()).collect();
            let around = Some(directory.as_str()).filter(|directory| !directory.is_empty());
            let module: Vec<&str> = around.into_iter().chain(modules).collect();
            let start = Denoted::Module(vec![self.python_module(module.join("/"))]);
            return self.follow(start, &all, search);
        }
        let all: Vec<&str> = path.split('.').chain(names.iter().copied()).collect();
        for length in (1..=all.len()).rev() {
            let named = self.python.named(file, &all[..length].join("."));
            if !named.is_empty() {
                let modules = named.into_iter().map(|(directory, file)| Module {
                    file: file.map(str::to_string),
                    directory,
                    namespace: String::new(),
                });
                let start = Denoted::Module(modules.collect());
                return self.follow(start, &all[length..], search);
            }
        }
        foreign
    }

    /// The Python module at `path`, without extension.
    fn python_module(&self, path: String) -> Module {
        let package = if path.is_empty() {
            "__init__.py".to_string()
        } else {
            format!("{path}/__init__.py")
        };
        let files = [format!("{path}.py"), format!("{path}.pyi"), package];
        Module {
            file: files
                .into_iter()
                .find(|file| self.by_file.contains_key(file)),
            directory: path,
            namespace: String::new(),
        }
    }

    /// What the `names` read from `start` in turn stand for, as far as modules
    /// tell.
    fn follow<'p>(&self, start: Denoted, names: &[&'p str], search: &mut Search) -> Followed<'p> {
        let mut denoted = start;
        let mut rest = names;
        while let (Denoted::Module(modules), Some((name, others))) = (&denoted, rest.split_first())
        {
            denoted = self.member_of_modules(modules, name, search);
            rest = others;
        }
        Followed {
            denoted,
            rest: rest.to_vec(),
        }
    }

    /// What `name` read from `modules` stands for.
    fn member_of_modules(&self, modules: &[Module], name: &str, search: &mut Search) -> Denoted {
        match self.found_in(modules, name, search) {
            Some(Denoted::Declared(uuid)) => return self.stands_for(uuid),
            Some(found) => return found,
            None => {}
        }
        let namespaces = self.namespaces_in(modules, name);
        if !namespaces.is_empty() {
            return Denoted::Module(namespaces);
        }
        let is_python = |module: &&Module| {
            let file = module.file.as_deref();
            file.is_none_or(|file| LanguageFamily::of_file(file) == Some(LanguageFamily::Python))
        };
        let submodules: Vec<Module> = modules
            .iter()
            .filter(|module| module.namespace.is_empty())
            .filter(is_python)
            .map(|module| {
                let separator = if module.directory.is_empty() { "" } else { "/" };
                self.python_module(format!("{}{separator}{name}", module.directory))
            })
            .filter(|module| module.file.is_some() || self.python.is_directory(&module.directory))
            .collect();
        if submodules.is_empty() {
            Denoted::Missing(modules.to_vec())
        } else {
            Denoted::Module(submodules)
        }
    }

    fn callable_in(&self, file: &str, name: &str) -> impl Iterator<Item = &Declaration> {
        let named = self.by_file.get(file).and_then(|names| names.get(name));
        named
            .into_iter()
            .flatten()
            .filter(|declared| declared.sort != Sort::Value || declared.place == Place::Class)
    }

    /// What `function`, one of `file`, declares as `name` in its body for the
    /// object it returns: the only method of an object written after a function
    /// of its own (`return { open() { open() } }`), else that function, else
    /// every method.
    pub(super) fn declared_by(&self, function: &Uuid, file: &str, name: &str) -> Vec<Uuid> {
        let Some(&(first, last)) = self.lines.get(function) else {
            return Vec::new();
        };
        let mut declared = self.on_lines(file, (first, last), name);
        declared.retain(|declared| {
            matches!(declared.place, Place::Object | Place::Function) && declared.uuid != *function
        });
        let own = declared
            .iter()
            .find(|declared| declared.block == Some((first, last)));
        let Some(own) = own else {
            return declared.iter().map(|declared| declared.uuid).collect();
        };
        let mut methods = declared
            .iter()
            .filter(|declared| declared.place == Place::Object);
        match (methods.next(), methods.next()) {
            (Some(method), None) if method.line > own.line => vec![method.uuid],
            _ => vec![own.uuid],
        }
    }

    /// The function of `file` that the one named `name` there returns what it
    /// returns of.
    pub(super) fn wrapped_by(&self, file: &str, name: &str) -> Option<Uuid> {
        let mut given = self.given.get(file)?.iter();
        let (_, wrapped) = given.find(|(given, _)| given.strip_suffix("()") == Some(name))?;
        self.declared_in(file, wrapped, Used::Called)
    }

    /// What the object that `owner`, named `fqn` in `file`, is or returns has
    /// as `name`, when that is the name of something else: `halt` for `stop`
    /// in `const api = { stop: halt }`. `Some(None)` for what no file declares.
    pub(super) fn renamed_in(
        &self,
        owner: &Uuid,
        fqn: &str,
        file: &str,
        name: &str,
    ) -> Option<Option<Uuid>> {
        let is_member = |given: &str| {
            let object = given
                .strip_suffix("()")
                .and_then(|it| it.strip_suffix(name));
            let object = object.and_then(|it| it.strip_suffix('.'));
            object.is_some_and(|it| it.strip_suffix("()").unwrap_or(it) == fqn)
        };
        let mut given = self.given.get(file)?.iter();
        let (_, path) = given.find(|(given, _)| is_member(given))?;
        let Some((module, original)) = path.rsplit_once('#') else {
            let own = self.declared_by(owner, file, path).first().copied();
            return Some(own.or_else(|| self.declared_in(file, path, Used::Called)));
        };
        let Denoted::Module(modules) = self.specified(file, module) else {
            return Some(None);
        };
        Some(self.exported_as(&modules, original))
    }

    /// What `modules` export as `name`, by default for [`DEFAULT_EXPORT`].
    fn exported_as(&self, modules: &[Module], name: &str) -> Option<Uuid> {
        if name == DEFAULT_EXPORT {
            self.default_of(modules)
        } else {
            self.exported(modules, name, Used::Called)
        }
    }

    /// What the object `path` of `file`, or the prototype of the function of
    /// that name, is made of: [`Part::Written`] at least for an object.
    pub(super) fn parts_of(&self, file: &str, path: &str) -> Vec<Part> {
        let parts = self.told_parts(file, path).iter();
        parts.map(|part| self.part(file, part)).collect()
    }

    fn told_parts(&self, file: &str, path: &str) -> &[String] {
        let of_file = self.parts.get(file);
        let parts = of_file.and_then(|paths| paths.get(path));
        parts.map_or(&[], Vec::as_slice)
    }

    /// The function `name` written in an object that the prototype of the
    /// function `path` of `file` is given, not in one of that object.
    /// `Some(None)` for one that is no entity.
    pub(super) fn written_for(&self, file: &str, path: &str, name: &str) -> Option<Option<Uuid>> {
        let mut functions = self.told_parts(file, path).iter();
        let lines = functions.find_map(|part| {
            let (function, lines) = written(part)?;
            (function == name).then_some(lines)
        })?;
        Some(self.declared_on(file, lines, name).first().copied())
    }

    fn part(&self, file: &str, part: &str) -> Part {
        if part.is_empty() || written(part).is_some() {
            return Part::Written;
        }
        let (name, is_result) = match part.strip_suffix("()") {
            Some(function) => (function, true),
            None => (part, false),
        };
        let found = match name.rsplit_once('#') {
            None if name == ANY_PART => return Part::Unknown,
            None => match undeclared(name) {
                Some(path) if !self.declares_global(path) => return Part::Platform,
                Some(path) => self.global(path),
                None => self.given_by(file, name, Used::Called),
            },
            Some((module, original)) => match self.specified(file, module) {
                Denoted::Module(modules) => self.exported_as(&modules, original),
                Denoted::Foreign => return Part::Foreign,
                _ => return Part::Unknown,
            },
        };
        let found = found.map(|uuid| self.aliases.get(&uuid).copied().unwrap_or(uuid));
        match found {
            Some(uuid) if is_result => Part::ResultOf(uuid),
            Some(uuid) => Part::Of(uuid),
            None => Part::Unknown,
        }
    }

    /// Whether some script declares what `path`, one of no file in particular,
    /// starts with: `Phaser` for `Phaser.Sprite`.
    fn declares_global(&self, path: &str) -> bool {
        let root = path.split('.').next().unwrap_or(path);
        self.in_scripts(root).next().is_some() || self.namespace_files.contains_key(root)
    }

    /// Whether the function or the method `member` of `file` is written in a
    /// function or in a value of the file that `other` is not in, or in an
    /// object given to a prototype: what is that of `other` is told by
    /// [`Self::written_for`].
    pub(super) fn is_held_apart(&self, file: &str, member: &Uuid, other: &Uuid) -> bool {
        let first_line = |uuid| self.lines.get(uuid).map(|(first, _)| *first);
        let (Some(line), Some(other_line)) = (first_line(member), first_line(other)) else {
            return false;
        };
        let parts = self.parts.get(file).into_iter().flat_map(HashMap::values);
        let mut objects = parts.flatten().filter(|part| part.starts_with('{'));
        let is_of_prototype = objects.any(|part| {
            written(part).is_some_and(|(_, (first, last))| (first..=last).contains(&line))
        });
        let declared = self.by_file.get(file).into_iter().flat_map(HashMap::values);
        let mut holders = declared.flatten().filter(|declared| {
            declared.place == Place::Module && ![*member, *other].contains(&declared.uuid)
        });
        is_of_prototype
            || holders.any(|holder| {
                let lines = self.lines.get(&holder.uuid);
                lines.is_some_and(|&(first, last)| {
                    let holds = |line| (first..=last).contains(&line);
                    holds(line) && !holds(other_line)
                })
            })
    }

    /// The functions named `name` that the objects and the functions on some
    /// lines of `file` declare.
    fn on_lines(&self, file: &str, (first, last): (usize, usize), name: &str) -> Vec<&Declaration> {
        self.callable_in(file, name)
            .filter(|declared| declared.place != Place::Namespace)
            .filter(|declared| (first..=last).contains(&declared.line))
            .collect()
    }

    /// The methods named `name` of the object written on some lines of `file`.
    pub(super) fn declared_on(&self, file: &str, lines: (usize, usize), name: &str) -> Vec<Uuid> {
        let declared = self.on_lines(file, lines, name).into_iter();
        // One of a class is that of an object a field of it is given.
        let methods = declared.filter(|declared| declared.place != Place::Function);
        methods.map(|declared| declared.uuid).collect()
    }

    /// Every declaration of `name` in `file` with its line, the members of its
    /// classes, of its objects and of its namespaces included, but for its
    /// variables.
    pub(super) fn named_in(&self, file: &str, name: &str) -> impl Iterator<Item = (Uuid, usize)> {
        self.callable_in(file, name)
            .map(|declared| (declared.uuid, declared.line))
    }

    /// [`Self::named_in`] without the members of the namespaces, which are
    /// none of a value of the file.
    pub(super) fn members_in(&self, file: &str, name: &str) -> impl Iterator<Item = Uuid> {
        self.callable_in(file, name)
            .filter(|declared| declared.place != Place::Namespace)
            .map(|declared| declared.uuid)
    }

    /// [`Self::members_in`] each file of `modules`.
    pub(super) fn members_in_modules(&self, modules: &[Module], name: &str) -> Vec<Uuid> {
        let files = modules.iter().filter_map(Module::whole_file);
        files.flat_map(|file| self.members_in(file, name)).collect()
    }

    /// The declaration `modules` export by default, or as `name`.
    pub(super) fn default_export(
        &self,
        modules: &[Module],
        name: &str,
        used: Used,
    ) -> Option<Uuid> {
        self.default_of(modules)
            .or_else(|| self.exported(modules, name, used))
            .map(|uuid| self.aliases.get(&uuid).copied().unwrap_or(uuid))
    }

    /// The entity standing in `file` for what it imports or requires as
    /// `name`, if it has one.
    pub(super) fn own_name(&self, file: &str, name: &str) -> Option<Uuid> {
        self.declared_in(file, name, Used::Read)
    }
}

/// The order in which the modules a file imports one name from are believed:
/// `try: import json` may be followed by a module of the repository.
fn certainty(denoted: &Denoted) -> usize {
    match denoted {
        Denoted::Declared(_) => 0,
        Denoted::Module(_) => 1,
        Denoted::Missing(_) => 2,
        Denoted::Unknown | Denoted::Undeclared => 3,
        Denoted::Foreign => 4,
    }
}
