//! FQN qualification for Rust entities and inline `mod` context extraction.
//!
//! Production passes here rewrite every Rust entity's FQN so it is anchored at
//! its owning crate, its module path (derived from the file's location within
//! `src/`), and any **inline** `mod foo { ... }` blocks that contain it. This
//! prevents same-named entities in different crates or files from colliding on
//! the bare name, and lets consumers tell `#[cfg(test)]`-gated code apart from
//! production code.

use super::calls::MODULE_PATH_END;
use super::facts::{SelfType, WrittenFacts, attributes_of, collect_facts};
use super::impls::{TraitImpl, collect_trait_impls};
use super::uses::{
    GLOB, ImplPath, UseBinding, collect_impl_paths, collect_use_bindings, crate_relative_path,
};
use crate::models::{EntityKind, ParsedEntity, ReferenceIntent, RustFileFacts};
use crate::pipeline::parser::context::RustFileKind;
use crate::pipeline::parser::utils::{node_text, parse_source};
use crate::pipeline::rust_crate_discovery::CrateDiscovery;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use tree_sitter::Node;

/// The repository Rust files are qualified against: its root (the
/// `ParseConfig::repo_path`) and its crates, discovered once per parse run
/// (issue #95).
pub(crate) struct RustRepo<'a> {
    pub root: &'a Path,
    pub crates: &'a CrateDiscovery,
}

/// An inline Rust `mod foo { ... }` block (NOT external `mod foo;`).
///
/// Tracked so the FQN of every entity nested inside the block is anchored at
/// the module name (e.g. `crate::config::tests::test_x` rather than the
/// colliding `crate::config::test_x`) and so consumers of the index can tell
/// `#[cfg(test)]`-gated code apart from production code.
#[derive(Debug, Clone)]
struct RustModuleContext {
    name: String,
    start_line: usize,
    end_line: usize,
    /// `true` when at least one `#[cfg(test)]` (or `cfg_attr(test, ...)`)
    /// attribute is attached to this mod_item.
    is_cfg_test: bool,
}

/// Rewrite the FQN of every Rust entity in `entities` to be prefixed by its
/// owning crate name, module path, and any **inline** `mod foo { ... }`
/// blocks that contain it.
///
/// Before this pass each Rust entity carries a bare-name FQN (e.g. `Config`
/// for a struct or `Foo::new` for a method). After this pass the FQN is
/// anchored at the crate that owns the file (e.g.
/// `knot::config::Config`, `knot::config::Config::new`), so that two crates
/// defining the same type do not collide on the bare name.
///
/// Inline modules are walked here too: a function `test_x` declared inside
/// `#[cfg(test)] mod tests { ... }` in `src/config.rs` ends up with FQN
/// `knot::config::tests::test_x` AND `is_test_context = true`. Without this
/// the test function would either collide with same-named tests in other
/// files or fail to surface at all in `find_callers` queries.
///
/// `file_path` is the canonical **repo-relative** path produced by the
/// parser (§3.1 of `docs/specs/relative_file_paths.md`). Internally the
/// absolute path is reconstructed against `repo_path` because crate
/// discovery (`CrateDiscovery`) and `compute_rust_file_kind` index the
/// repository by absolute paths — only the **persisted** entity path is
/// relative. Existing callers passing absolute paths continue to work.
///
/// A `None` `repo`, a missing `Cargo.toml`, or a file outside any known
/// crate `src/` directory is treated as a no-op for that file.
///
/// Returns what is recorded for the file as a whole, `None` without a `repo`.
pub(crate) fn qualify_rust_fqns(
    entities: &mut [ParsedEntity],
    file_path: &str,
    repo: Option<&RustRepo<'_>>,
    source: Option<&str>,
) -> Option<QualifiedFile> {
    let repo = repo?;
    let repo_root = repo.root;

    let relative_path = std::path::Path::new(file_path);
    // §3.1 ordering constraint: crate discovery must use absolute paths.
    let absolute_path: std::path::PathBuf = if relative_path.is_absolute() {
        relative_path.to_path_buf()
    } else {
        repo_root.join(relative_path)
    };

    let crate_root = repo.crates.crate_for_file(&absolute_path);

    let file_kind = crate::pipeline::parser::context::compute_rust_file_kind(
        &absolute_path.to_string_lossy(),
        crate_root.map(|cr| cr.root_dir.as_path()),
        repo_root,
    );

    let crate_name = crate_root
        .map(|cr| cr.crate_name.as_str())
        .unwrap_or("__loose");

    // Inline `mod foo { ... }` blocks, `use` bindings and path-qualified
    // impl blocks: when available, the source is reparsed to gather them.
    // When `source` is `None` (e.g. legacy unit tests), the passes become
    // no-ops.
    let scopes = source.map(extract_rust_scopes).unwrap_or_default();
    let module_contexts = &scopes.modules;
    // The types each module of the file declares itself.
    let local_types: HashSet<(String, String)> = entities
        .iter()
        .filter(|e| is_rust_type_kind(&e.kind))
        .map(|e| {
            let (module, _) = inline_module_path_for_entity(module_contexts, e.start_line);
            (module, e.name.clone())
        })
        .collect();

    for entity in entities.iter_mut() {
        if entity.language != "rust" {
            continue;
        }
        if !is_qualifiable_rust_kind(&entity.kind) {
            continue;
        }
        let (inline_path, is_test) =
            inline_module_path_for_entity(module_contexts, entity.start_line);

        // A method of a type declared in another module is anchored at
        // that type, as its own module's methods are (issues #91, #107).
        if entity.kind == EntityKind::RustMethod
            && let Some(type_fqn) = foreign_self_type(
                entity,
                &ModuleScope {
                    inline_path: &inline_path,
                    file_kind: &file_kind,
                    crate_name,
                    scopes: &scopes,
                    local_types: &local_types,
                },
            )
        {
            entity.fqn = format!("{type_fqn}::{}", entity.name);
            entity.enclosing_class_fqn = Some(type_fqn);
            entity.is_test_context = is_test;
            continue;
        }

        let new_fqn =
            crate::pipeline::parser::context::compute_rust_qualified_fqn_with_inline_modules(
                &entity.name,
                &entity.kind,
                &file_kind,
                crate_name,
                &inline_path,
                entity.enclosing_class.as_deref(),
            );
        entity.fqn = new_fqn;
        entity.is_test_context = is_test;

        // For methods inside impl blocks, persist the FQN of the enclosing
        // class so the CONTAINS auto-link in Neo4j can match by FQN instead
        // of by bare name (which collides when fixtures define the same struct).
        if entity.kind == EntityKind::RustMethod
            && let Some(enclosing_class) = &entity.enclosing_class
        {
            let class_fqn =
                crate::pipeline::parser::context::compute_rust_qualified_fqn_with_inline_modules(
                    enclosing_class,
                    &EntityKind::RustStruct,
                    &file_kind,
                    crate_name,
                    &inline_path,
                    None,
                );
            entity.enclosing_class_fqn = Some(class_fqn);
        }
    }

    let paths = FilePaths::new(entities, &file_kind, crate_name, &scopes, &local_types);
    qualify_rust_references(entities, &paths);
    Some(QualifiedFile {
        trait_impls: recorded_trait_impls(&paths),
        facts: recorded_facts(entities, &paths),
        included_sources: scopes
            .facts
            .included_sources
            .iter()
            .filter_map(|included| included.path_from(file_path))
            .collect(),
    })
}

/// What a Rust file records for the whole of it, on its first entity.
pub(crate) struct QualifiedFile {
    /// See [`ParsedEntity::trait_impls`].
    pub trait_impls: Vec<String>,
    /// See [`ParsedEntity::rust_file`].
    pub facts: RustFileFacts,
    /// See [`ParsedEntity::included_sources`].
    pub included_sources: Vec<String>,
}

impl QualifiedFile {
    /// Whether it says something the entities of the file do not hold.
    pub(crate) fn is_empty(&self) -> bool {
        let RustFileFacts {
            reexports,
            ffi_names,
            trait_methods,
            // Of use to the calls of the file's entities only.
            imported: _,
        } = &self.facts;
        [
            &self.trait_impls,
            &self.included_sources,
            reexports,
            ffi_names,
            trait_methods,
        ]
        .iter()
        .all(|recorded| recorded.is_empty())
    }
}

/// Anchor at their crate the paths the reference intents of the file's Rust
/// entities name (issues #146, #150):
///
/// - a type a `use` binds, or written as a path, becomes its FQN: `Config`
///   with `use crate::beta::{Config}`, or `crate::beta::Config`, is
///   `qa::beta::Config`;
/// - the module path of a call does too: `crate::util::helper()` calls
///   `qa::util::helper`;
/// - so do the types a variable is declared with (issue #206), those a glob
///   import may bring in being named through [`GLOB`].
///
/// A path into another crate stays as written, its FQNs being anchored at
/// that crate's name; a type the module declares itself is left to the
/// resolver.
fn qualify_rust_references(entities: &mut [ParsedEntity], paths: &FilePaths<'_>) {
    for entity in entities.iter_mut().filter(|e| e.language == "rust") {
        for intent in &mut entity.reference_intents {
            let (written, line) = match intent {
                ReferenceIntent::RustTypedCall {
                    receiver_types,
                    line,
                    ..
                } => {
                    let paths = paths.at(*line);
                    for written in receiver_types.iter_mut().filter(|t| !is_primitive(t)) {
                        *written = paths.impl_name(&segments_of(written));
                    }
                    continue;
                }
                // Outside a crate, only the file's own declarations have an
                // FQN to name.
                _ if !paths.in_crate => continue,
                ReferenceIntent::TypeReference { type_name, line } => (type_name, *line),
                ReferenceIntent::Call {
                    receiver: Some(receiver),
                    line,
                    ..
                } if receiver.ends_with(MODULE_PATH_END) => (receiver, *line),
                ReferenceIntent::RustGenericPathCall {
                    module_path, line, ..
                } => (module_path, *line),
                _ => continue,
            };
            let paths = paths.at(line);
            let qualified = match written.strip_suffix(MODULE_PATH_END) {
                Some(module) => paths
                    .anchor(&segments_of(module))
                    .map(|path| format!("{path}{MODULE_PATH_END}")),
                None => paths.type_fqn(written),
            };
            if let Some(qualified) = qualified {
                *written = qualified;
            }
        }
    }
}

/// The trait implementations of the file, sorted, as
/// [`ParsedEntity::trait_impls`] holds them (issue #198).
fn recorded_trait_impls(paths: &FilePaths<'_>) -> Vec<String> {
    let recorded: BTreeSet<String> = paths
        .scopes
        .trait_impls
        .iter()
        .map(|found| {
            let paths = paths.at(found.line);
            let trait_name = paths.impl_name(&found.trait_path);
            format!("{trait_name} for {}", paths.impl_name(&found.self_type))
        })
        .collect();
    recorded.into_iter().collect()
}

/// The facts of the file, its paths qualified (see [`RustFileFacts`]).
fn recorded_facts(entities: &[ParsedEntity], paths: &FilePaths<'_>) -> RustFileFacts {
    let written = &paths.scopes.facts;
    let reexports: BTreeSet<String> = paths
        .scopes
        .uses
        .iter()
        .filter(|binding| binding.is_reexport)
        .map(|binding| {
            let scope = paths.scope(binding.module.clone());
            let name = scope
                .current
                .iter()
                .chain([&binding.name])
                .cloned()
                .collect::<Vec<_>>();
            let target = scope
                .anchor(&binding.path)
                .unwrap_or_else(|| binding.path.join("::"));
            format!("{}={target}", scope.in_crate(&name))
        })
        .collect();
    let fqns: HashMap<(&str, usize), &str> = entities
        .iter()
        .map(|e| ((e.name.as_str(), e.start_line), e.fqn.as_str()))
        .collect();
    let trait_methods: BTreeSet<String> = written
        .trait_methods
        .iter()
        .filter_map(|found| {
            let fqn = match &found.method {
                Some((name, line)) => fqns.get(&(name.as_str(), *line))?,
                None => "",
            };
            let trait_name = &found.trait_name;
            let self_type = match &found.self_type {
                None => return Some(format!("{fqn}={trait_name}")),
                Some(SelfType::Any) => "*".to_string(),
                Some(SelfType::Primitive(name)) => name.clone(),
                Some(SelfType::Path(path)) => path.last()?.clone(),
            };
            Some(format!("{fqn}={trait_name} for {self_type}"))
        })
        .collect();
    let exported = written.exports.iter().filter_map(|export| {
        let fqn = fqns.get(&(export.name.as_str(), export.line))?;
        Some(format!("{} {}={fqn}", export.language, export.symbol))
    });
    let ffi_names: BTreeSet<String> = written.foreign.iter().cloned().chain(exported).collect();
    RustFileFacts {
        reexports: reexports.into_iter().collect(),
        ffi_names: ffi_names.into_iter().collect(),
        trait_methods: trait_methods.into_iter().collect(),
        imported: written.imported.iter().cloned().collect(),
    }
}

/// `str`, `u8`: a type of the language, which no path names.
fn is_primitive(name: &str) -> bool {
    matches!(
        name,
        "str" | "bool" | "char" | "f32" | "f64" | "usize" | "isize"
    ) || name
        .strip_prefix(['u', 'i'])
        .is_some_and(|bits| matches!(bits, "8" | "16" | "32" | "64" | "128"))
}

/// The paths a file writes, by the line they are written on.
struct FilePaths<'a> {
    /// What the FQNs of the file start with: its crate, or for a file
    /// outside `src/` the synthetic path its entities are anchored at.
    root: String,
    /// Whether it is a file of a crate's `src/`.
    in_crate: bool,
    module_path: &'a str,
    scopes: &'a RustScopes,
    local_types: &'a HashSet<(String, String)>,
    /// The FQN of the types the file declares, by inline module and name.
    declared: HashMap<(String, String), String>,
    /// `(inline module, name)` of the modules the file declares
    /// (`mod util;`).
    local_modules: HashSet<(String, String)>,
}

impl<'a> FilePaths<'a> {
    fn new(
        entities: &[ParsedEntity],
        file_kind: &'a RustFileKind,
        crate_name: &str,
        scopes: &'a RustScopes,
        local_types: &'a HashSet<(String, String)>,
    ) -> Self {
        let (root, module_path) = match file_kind {
            RustFileKind::CrateSrc { module_path } => {
                (crate_name.to_string(), module_path.as_str())
            }
            RustFileKind::Fixture { synthetic_path } => {
                (format!("__fixture::{synthetic_path}"), "")
            }
            RustFileKind::Loose { synthetic_path } => (format!("__loose::{synthetic_path}"), ""),
        };
        let key = |e: &ParsedEntity| {
            let (module, _) = inline_module_path_for_entity(&scopes.modules, e.start_line);
            (module, e.name.clone())
        };
        let local_modules = entities
            .iter()
            .filter(|e| e.kind == EntityKind::RustModule)
            .map(key)
            .collect();
        let mut declared = HashMap::new();
        for entity in entities.iter().filter(|e| is_rust_type_kind(&e.kind)) {
            declared
                .entry(key(entity))
                .or_insert_with(|| entity.fqn.clone());
        }
        Self {
            root,
            in_crate: matches!(file_kind, RustFileKind::CrateSrc { .. }),
            module_path,
            scopes,
            local_types,
            declared,
            local_modules,
        }
    }

    fn at(&self, line: usize) -> PathScope<'_> {
        self.scope(inline_module_path_for_entity(&self.scopes.modules, line).0)
    }

    /// The scope of the inline module `inline_path`.
    fn scope(&self, inline_path: String) -> PathScope<'_> {
        PathScope {
            file: self,
            current: self
                .module_path
                .split("::")
                .chain(inline_path.split("::"))
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
            inline_path,
        }
    }
}

fn segments_of(path: &str) -> Vec<String> {
    path.split("::").map(str::to_string).collect()
}

/// Where a path is written: the inline module `inline_path` of a file.
struct PathScope<'a> {
    file: &'a FilePaths<'a>,
    /// The crate-relative segments of that module.
    current: Vec<String>,
    inline_path: String,
}

impl PathScope<'_> {
    /// The `use` of the module binding `name`, a glob excepted.
    fn binding(&self, name: &str) -> Option<&UseBinding> {
        self.file
            .scopes
            .uses
            .iter()
            .find(|b| b.module == self.inline_path && b.name == name && name != GLOB)
    }

    /// The crate-anchored path `written` names, through `crate`, `self` or
    /// `super`, a `use` of its first segment, or a module the file declares.
    /// `None` when it names none of them: another crate, as written.
    fn anchor(&self, written: &[String]) -> Option<String> {
        let (first, rest) = written.split_first()?;
        // `use cfg::cfg;` binds the name its own path starts with.
        let binding = self.binding(first).filter(|b| b.path != written);
        let written: Vec<String> = match binding {
            Some(binding) => binding.path.iter().chain(rest).cloned().collect(),
            None => written.to_vec(),
        };
        let first = written.first()?;
        let path = if let Some(path) = crate_relative_path(&written, &self.current) {
            path
        } else if self
            .file
            .local_modules
            .contains(&(self.inline_path.clone(), first.clone()))
        {
            self.current.iter().chain(&written).cloned().collect()
        } else {
            return (written.len() > 1).then(|| written.join("::"));
        };
        Some(self.in_crate(&path))
    }

    /// The path of the crate-relative segments `path`.
    fn in_crate(&self, path: &[String]) -> String {
        std::iter::once(self.file.root.as_str())
            .chain(path.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("::")
    }

    /// The FQN of the type or trait an impl block, or the declaration of a
    /// variable, names `written`. A name the module neither declares nor
    /// imports is one of a glob import, else of a scope not read here (the
    /// prelude, the `use` of a function body): the module it comes from is
    /// then [`GLOB`].
    fn impl_name(&self, written: &[String]) -> String {
        let [name] = written else {
            return self.anchor(written).unwrap_or_else(|| written.join("::"));
        };
        let key = (self.inline_path.clone(), name.clone());
        if let Some(fqn) = self.file.declared.get(&key) {
            return fqn.clone();
        }
        if let Some(binding) = self.binding(name) {
            let path = &binding.path;
            return self.anchor(path).unwrap_or_else(|| path.join("::"));
        }
        let mut path = glob_module(&self.file.scopes.uses, &self.inline_path, &self.current)
            .and_then(|module| crate_relative_path(module, &self.current))
            .unwrap_or_default();
        // `use super::*;` in an inline module: what the file itself declares
        // or imports.
        if let Some(outer) = self.enclosing_module(&path) {
            return outer.impl_name(written);
        }
        path.extend([GLOB.to_string(), name.clone()]);
        self.in_crate(&path)
    }

    /// The scope of the module at the crate-relative `path`, when it is one of
    /// the file enclosing this one.
    fn enclosing_module(&self, path: &[String]) -> Option<PathScope<'_>> {
        let inline: Vec<&str> = self
            .inline_path
            .split("::")
            .filter(|s| !s.is_empty())
            .collect();
        let kept = path.len().checked_sub(self.current.len() - inline.len())?;
        (kept < inline.len() && self.current.starts_with(path))
            .then(|| self.file.scope(inline[..kept].join("::")))
    }

    /// The FQN a type reference `name` denotes: a path, or a name a `use`
    /// binds. `Config` is also the path of `use crate::beta::Config as Cfg`,
    /// whose reference names the imported type. `None` for a type the
    /// module declares, or a name no `use` binds.
    fn type_fqn(&self, name: &str) -> Option<String> {
        let segments = segments_of(name);
        if segments.len() > 1 {
            return self.anchor(&segments);
        }
        if self
            .file
            .local_types
            .contains(&(self.inline_path.clone(), name.to_string()))
        {
            return None;
        }
        let path = match self.binding(name) {
            Some(binding) => &binding.path,
            None => {
                let mut renamed = self.file.scopes.uses.iter().filter(|b| {
                    b.module == self.inline_path
                        && b.name != GLOB
                        && b.path.last().is_some_and(|last| last == name)
                });
                match (renamed.next(), renamed.next()) {
                    (Some(binding), None) => &binding.path,
                    _ => return None,
                }
            }
        };
        self.anchor(path)
    }
}

/// Return the inline module suffix (e.g. `"tests"` or `"outer::inner"`) that
/// contains an entity at `line`, plus whether any enclosing module is
/// `#[cfg(test)]`-gated.
///
/// A module *contains* an entity when the entity sits **strictly inside**
/// the module's line range — `module.start_line < line <= module.end_line`.
/// The strict lower bound prevents a `mod tests` entity from listing itself
/// as its own enclosing module.
fn inline_module_path_for_entity(contexts: &[RustModuleContext], line: usize) -> (String, bool) {
    let mut containing: Vec<&RustModuleContext> = contexts
        .iter()
        .filter(|m| line > m.start_line && line <= m.end_line)
        .collect();

    // Outermost first → predictable `outer::inner` ordering regardless of
    // walk order in `extract_rust_scopes`.
    containing.sort_by_key(|m| m.start_line);

    let path = containing
        .iter()
        .map(|m| m.name.as_str())
        .collect::<Vec<_>>()
        .join("::");
    let is_test = containing.iter().any(|m| m.is_cfg_test);
    (path, is_test)
}

/// What the source of a Rust file says about its scopes.
#[derive(Default)]
struct RustScopes {
    /// Its inline `mod foo { ... }` blocks.
    modules: Vec<RustModuleContext>,
    /// The names its module-level `use` declarations bind.
    uses: Vec<UseBinding>,
    /// Its impl blocks whose self type is written as a path.
    impl_paths: Vec<ImplPath>,
    /// Its `impl Trait for Type` blocks.
    trait_impls: Vec<TraitImpl>,
    /// What it writes for the calls of other files.
    facts: WrittenFacts,
}

/// The module an impl block sits in: the inline module `inline_path` of a
/// file of the crate `crate_name`.
struct ModuleScope<'a> {
    inline_path: &'a str,
    file_kind: &'a RustFileKind,
    crate_name: &'a str,
    scopes: &'a RustScopes,
    /// `(inline module, name)` of the types the file declares.
    local_types: &'a HashSet<(String, String)>,
}

/// The FQN of the self type of the impl block holding `method`, when the
/// type is declared in another module of the crate than the block:
///
/// - the self type is written as a path: `impl super::Model` (issue #107);
/// - a `use` of the module imports it: `use super::Model; impl Model` in
///   `src/model/ops.rs` implements `<crate>::model::Model`, not a
///   `<crate>::model::ops::Model` (issue #91);
/// - the module does not declare it and a glob import brings it in:
///   `use super::*; impl Model` (issue #107). With several globs from the
///   crate, the one of `super` is taken, the usual way to split an impl.
///
/// `None` otherwise: the type is then declared in the module itself, or
/// comes from another crate.
fn foreign_self_type(method: &ParsedEntity, module: &ModuleScope<'_>) -> Option<String> {
    let class = method.enclosing_class.as_deref()?;
    let RustFileKind::CrateSrc { module_path } = module.file_kind else {
        return None;
    };
    let current: Vec<String> = module_path
        .split("::")
        .chain(module.inline_path.split("::"))
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let bound = |name: &str| {
        module
            .scopes
            .uses
            .iter()
            .find(|b| b.module == module.inline_path && b.name == name && name != GLOB)
    };
    let impl_path = module
        .scopes
        .impl_paths
        .iter()
        .filter(|i| method.start_line > i.start_line && method.start_line <= i.end_line)
        .max_by_key(|i| i.start_line);

    let written: Vec<String> = if let Some(impl_path) = impl_path {
        // `use crate::model; impl model::Model`: the first segment may be
        // a name a `use` binds.
        let (first, rest) = impl_path.path.split_first()?;
        let head = bound(first).map_or_else(|| vec![first.clone()], |b| b.path.clone());
        head.into_iter().chain(rest.iter().cloned()).collect()
    } else if let Some(binding) = bound(class) {
        binding.path.clone()
    } else if !module
        .local_types
        .contains(&(module.inline_path.to_string(), class.to_string()))
    {
        let mut path = glob_module(&module.scopes.uses, module.inline_path, &current)?.clone();
        path.push(class.to_string());
        path
    } else {
        return None;
    };
    let path = crate_relative_path(&written, &current)?;
    Some(
        std::iter::once(module.crate_name)
            .chain(path.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("::"),
    )
}

/// The module of the crate a glob import of the inline module `inline_path`,
/// at `current` in the crate, brings names from: the only one, or with
/// several the one of `super`.
fn glob_module<'a>(
    uses: &'a [UseBinding],
    inline_path: &str,
    current: &[String],
) -> Option<&'a Vec<String>> {
    let globs: Vec<&Vec<String>> = uses
        .iter()
        .filter(|b| b.module == inline_path && b.name == GLOB)
        .map(|b| &b.path)
        .filter(|path| crate_relative_path(path, current).is_some())
        .collect();
    match globs.as_slice() {
        [only] => Some(only),
        _ => globs
            .into_iter()
            .find(|path| path.as_slice() == ["super".to_string()]),
    }
}

/// Reparse `source` and walk the tree to enumerate every inline
/// `mod foo { ... }` block, including its line range and whether it is
/// `#[cfg(test)]`-gated, and every name the module-level `use`
/// declarations bind.
///
/// External declarations (`mod foo;` with no body) are intentionally ignored
/// because they don't introduce a textual scope in the current file.
fn extract_rust_scopes(source: &str) -> RustScopes {
    let mut parser = tree_sitter::Parser::new();
    if parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .is_err()
    {
        return Default::default();
    }
    let Ok(tree) = parse_source(&mut parser, source) else {
        return Default::default();
    };

    let source_bytes = source.as_bytes();
    let mut modules = Vec::new();
    collect_inline_mod_items(&tree.root_node(), source_bytes, &mut modules);
    RustScopes {
        modules,
        uses: collect_use_bindings(tree.root_node(), source_bytes),
        impl_paths: collect_impl_paths(tree.root_node(), source_bytes),
        trait_impls: collect_trait_impls(tree.root_node(), source_bytes),
        facts: collect_facts(tree.root_node(), source_bytes),
    }
}

/// Walk the AST recursively, pushing every inline `mod_item` (one whose body
/// is a `declaration_list`) into `out`.
fn collect_inline_mod_items(node: &Node<'_>, source: &[u8], out: &mut Vec<RustModuleContext>) {
    if node.kind() == "mod_item"
        && let Some(ctx) = build_module_context(node, source)
    {
        out.push(ctx);
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_inline_mod_items(&child, source, out);
    }
}

/// Build a [`RustModuleContext`] for a `mod_item` node, returning `None` for
/// external declarations (`mod foo;` without a body).
fn build_module_context(node: &Node<'_>, source: &[u8]) -> Option<RustModuleContext> {
    // Find both the name and the body within this mod_item's direct children.
    let mut name: Option<String> = None;
    let mut has_body = false;
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "identifier" if name.is_none() => {
                name = Some(node_text(child, source).to_string());
            }
            "declaration_list" => {
                has_body = true;
            }
            _ => {}
        }
    }

    let name = name?;
    if !has_body {
        return None;
    }

    let is_cfg_test = node_attribute_marks_cfg_test(node, source);
    Some(RustModuleContext {
        name,
        start_line: node.start_position().row + 1,
        end_line: node.end_position().row + 1,
        is_cfg_test,
    })
}

/// Return `true` when an attribute of `mod_node` contains `cfg(test)` or
/// `cfg_attr(test, ...)`.
fn node_attribute_marks_cfg_test(mod_node: &Node<'_>, source: &[u8]) -> bool {
    attributes_of(*mod_node, source)
        .iter()
        .any(|attribute| attribute_text_marks_cfg_test(attribute))
}

/// Detect whether an attribute string carries a `cfg(test)` guard.
///
/// Accepts both the canonical `#[cfg(test)]` and the indirect
/// `#[cfg_attr(test, ...)]` form because both gate compilation on the
/// `test` profile.
fn attribute_text_marks_cfg_test(text: &str) -> bool {
    let normalised: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    normalised.contains("cfg(test)") || normalised.contains("cfg_attr(test,")
}

fn is_rust_type_kind(kind: &EntityKind) -> bool {
    matches!(
        kind,
        EntityKind::RustStruct
            | EntityKind::RustEnum
            | EntityKind::RustUnion
            | EntityKind::RustTrait
            | EntityKind::RustTypeAlias
    )
}

fn is_qualifiable_rust_kind(kind: &EntityKind) -> bool {
    matches!(
        kind,
        EntityKind::RustStruct
            | EntityKind::RustEnum
            | EntityKind::RustUnion
            | EntityKind::RustTrait
            | EntityKind::RustImpl
            | EntityKind::RustFunction
            | EntityKind::RustMethod
            | EntityKind::RustMacroDef
            | EntityKind::RustTypeAlias
            | EntityKind::RustConstant
            | EntityKind::RustStatic
            | EntityKind::RustModule
    )
}
