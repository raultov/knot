//! Binding again the references of files a run did not re-index.
//!
//! References are resolved for the files of a run only, yet what an unchanged
//! file refers to depends on every other one: a function added after its
//! caller was indexed (issue #192), a signature edited (issue #193), a
//! homonym declared elsewhere, another superclass given to a class it uses. A
//! `--clean` run sees them all. An incremental one compares what the files it
//! re-indexes declared before and after it, and resolves again the references
//! of the unchanged files mentioning a name that was added, removed or
//! declared otherwise.
//!
//! What a file gives others may change without it: a name it takes from a
//! module, the members its type inherits. The files using that are bound again
//! too ([`given`]).
//!
//! These files are parsed, never embedded nor written: their entities are the
//! ones the graph already holds, so only the edges that differ are created or
//! deleted. A run that edits function bodies changes no declaration and reads
//! no other file.

mod given;
mod reexports;
#[cfg(test)]
mod test_utils;
#[cfg(test)]
mod value_tests;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Result;
use rayon::prelude::*;
use tokio::sync::mpsc;
use tracing::info;
use uuid::Uuid;

use given::{Given, Packages, given_by, is_unnamed_export, segment_of_specifier, supertypes_of};
use reexports::{Brought, Elsewhere, elsewhere, is_reexport};

use crate::cli_tools::kinds::{PROSE_KINDS, TYPE_KINDS};
use crate::config::Config;
use crate::db::graph::{
    Declaration, DeclarationExt, GraphDb, Placed, RepoQueryExt, RustFiles, StoredEdge, Supertype,
    Supertypes, ToldTypes, with_owners,
};
use crate::models::value_types::{OF_FILE, imports_naming, is_import, names_told, root_of};
use crate::models::{EntityKind, LanguageFamily, ParsedEntity, RelationshipType, ResolutionEntity};
use crate::pipeline::files::{read_source, to_repo_relative};
use crate::pipeline::ingest::{
    NpmPackage, RootsOfFiles, imported_package, scope_of, simple_name, types_named_after,
};
use crate::pipeline::parser::languages::javascript::{DEFAULT_EXPORT, WHOLE_MODULE};
use crate::pipeline::parser::languages::rust::{OR, USED_AS};
use crate::pipeline::parser::{FileReadCallback, ParseCallbacks, ParseConfig, parse_files_stream};
use crate::pipeline::state::{IndexState, ReadHashes};

/// Extensions of the files whose entities refer to nothing by name:
/// documentation, stylesheets, data and build manifests.
const UNREFERRING_EXTENSIONS: &[&str] = &[
    "md",
    "markdown",
    "css",
    "scss",
    "sass",
    "json",
    "properties",
    "toml",
    "xml",
    "csproj",
    "props",
];

/// Kinds no reference is resolved to by name, documentation aside.
const UNREFERRED_KINDS: &[&str] = &[
    "http_endpoint",
    "http_client_call",
    "project_identity",
    "build_dependency",
    "build_plugin",
    "build_task",
];

/// The kind of a VCL file, and of the `include` lines naming one.
const VCL_FILE_KIND: &str = "vcl_version";

/// What the kinds of the resources of Kubernetes start with.
const K8S_KINDS: &str = "k8s_";

/// The kinds of a part of a class of Objective-C, and of its properties.
const OBJC_CATEGORY_KIND: &str = "objc_category";
const OBJC_PROPERTY_KIND: &str = "objc_property";

/// The edges no reference resolved by name produces: those of a file's own
/// entities, of the files a page imports, and of the HTTP links' own pass.
const UNNAMED_EDGES: &[&str] = &[
    "CONTAINS",
    "ROUTES_TO",
    "HTTP_CALLS",
    "IMPORTS_SCRIPT",
    "IMPORTS_STYLESHEET",
];

/// Python's constructor: a call of the class, or of a subclass, binds to it.
const PYTHON_CONSTRUCTOR: &str = "__init__";

/// The unchanged files that a run binds again.
#[derive(Debug, Default)]
pub(crate) struct Rebound {
    pub(crate) entities: Vec<ResolutionEntity>,
    /// What others give something from among what changed for them.
    rebased: Mentioned,
}

/// What the files an incremental run re-indexes or removes declared before it.
pub(crate) struct DeclaredBefore {
    declarations: BTreeSet<Declaration>,
    supertypes: Supertypes,
    told_types: Vec<ToldTypes>,
    /// The crates the Rust files were compiled in, `None` when the run changes
    /// no file of that language.
    rust_roots: Option<RootsOfFiles>,
    /// Whether the previous run did not end: the graph may already hold what
    /// this one declares, without the edges into it.
    after_unfinished_run: bool,
}

impl DeclaredBefore {
    /// Read them, before the entities of `files` (repo-relative) are deleted,
    /// `added` being the files the run indexes besides.
    pub(crate) async fn read(
        graph_db: &GraphDb,
        repo_name: &str,
        files: &[String],
        added: &[String],
        after_unfinished_run: bool,
    ) -> Result<Self> {
        let has_rust = files.iter().chain(added).any(|file| file.ends_with(".rs"));
        let rust_roots = match has_rust {
            true if after_unfinished_run => Some(RootsOfFiles::new()),
            true => Some(graph_db.roots_of_rust_files(repo_name).await?),
            false => None,
        };
        Ok(Self {
            rust_roots,
            declarations: graph_db.declarations_in_files(repo_name, files).await?,
            supertypes: graph_db.supertypes_in_files(repo_name, files).await?,
            told_types: graph_db.told_types_in_files(repo_name, files).await?,
            after_unfinished_run,
        })
    }

    /// The FQNs these files declared something under.
    pub(crate) fn fqns(&self) -> impl Iterator<Item = &str> {
        self.declarations.iter().map(|found| found.fqn.as_str())
    }

    /// Whether the run, whose entities are `reindexed`, added a project of C#
    /// or removed one: a name of any C# file may stand for the type of another
    /// one, as one declared by several of them (issue #289).
    pub(crate) fn has_other_csharp_projects(&self, reindexed: &[ResolutionEntity]) -> bool {
        fn projects<'a>(files: impl Iterator<Item = &'a String>) -> BTreeSet<&'a str> {
            let files = files.map(String::as_str);
            files.filter(|file| file.ends_with(".csproj")).collect()
        }
        let before = projects(self.declarations.iter().map(|found| &found.file_path));
        let after = projects(reindexed.iter().map(|entity| &entity.file_path));
        before != after || (self.after_unfinished_run && !after.is_empty())
    }

    /// What the run changed, `reindexed` being the entities it indexed: every
    /// one of them after an unfinished run.
    async fn changed_by(
        &self,
        reindexed: &[ResolutionEntity],
        graph_db: &GraphDb,
        cfg: &Config,
    ) -> Result<ChangedDeclarations> {
        let repo_name = &cfg.repo_name;
        let has_other_csharp_projects = self.has_other_csharp_projects(reindexed);
        let after: BTreeSet<Declaration> =
            with_owners(reindexed.iter().map(Placed::from).collect());
        let before = if self.after_unfinished_run {
            Cow::Owned(self.declarations.difference(&after).cloned().collect())
        } else {
            Cow::Borrowed(&self.declarations)
        };
        let mut changed = ChangedDeclarations::between(&before, &after);
        changed.csharp_projects = has_other_csharp_projects;
        let told: Vec<ToldTypes> = reindexed.iter().filter_map(ToldTypes::of).collect();
        if self.after_unfinished_run {
            changed.add_told_types(&self.told_types, &[]);
            changed.add_told_types(&[], &told);
        } else {
            changed.add_told_types(&self.told_types, &told);
        }
        if let Some(before) = &self.rust_roots {
            let after = graph_db.roots_of_rust_files(repo_name).await?;
            changed.add_compiled_otherwise(before, &after, reindexed);
        }
        if !changed.compiled.is_empty() {
            changed.follow_included(&graph_db.included_sources(repo_name).await?);
        }
        if changed.needs_rust_files() {
            let repo_names = scope_of(graph_db, cfg).await;
            let rust = graph_db.rust_files(repo_name, &repo_names).await?;
            changed.follow_rust_files(&rust, &before, &after, self.after_unfinished_run);
        }
        let edits = supertype_edits(&self.supertypes, reindexed);
        let added: BTreeSet<&String> = edits.values().flat_map(|edit| &edit.added).collect();
        let added: Vec<String> = added.into_iter().cloned().collect();
        // One that no file of the repository or of its libraries declares was not
        // linked before either.
        let mut declared = HashSet::new();
        if !added.is_empty() {
            let repo_names = scope_of(graph_db, cfg).await;
            declared.extend(graph_db.declared_types(&repo_names, &added).await?);
        }
        changed.add_supertype_edits(edits, &declared);
        Ok(changed)
    }
}

/// How the supertypes a type is written with differ from those it was linked
/// to.
#[derive(Debug, Default, PartialEq, Eq)]
struct SupertypeEdit {
    removed: bool,
    /// The names it was not linked to: added, or declared by no file.
    added: BTreeSet<String>,
}

/// Those of several types, by the file and the name of each.
type SupertypeEdits = BTreeMap<(String, String), SupertypeEdit>;

/// The [`SupertypeEdit`] of each type of `reindexed`, those with none aside.
fn supertype_edits(stored: &Supertypes, reindexed: &[ResolutionEntity]) -> SupertypeEdits {
    // Several entities may share an FQN: a type and its `impl` blocks.
    let mut written: HashMap<(String, String), BTreeSet<String>> = HashMap::new();
    let mut names: HashMap<(&str, &str), &str> = HashMap::new();
    for entity in reindexed {
        names.insert((&entity.file_path, &entity.fqn), type_name(entity));
        written
            .entry((entity.file_path.clone(), entity.fqn.clone()))
            .or_default()
            .extend(supertypes_of(entity).names);
    }
    let mut edits = SupertypeEdits::new();
    for (key, written) in &written {
        let stored = stored.get(key).into_iter().flatten();
        let stored: BTreeSet<String> = stored.map(|supertype| supertype.name.clone()).collect();
        if stored != *written
            && let Some(name) = names.get(&(key.0.as_str(), key.1.as_str()))
        {
            let edit = edits.entry((key.0.clone(), name.to_string())).or_default();
            edit.removed |= !stored.is_subset(written);
            edit.added.extend(written.difference(&stored).cloned());
        }
    }
    edits
}

/// The npm packages of `repo_name`.
async fn packages_in(graph_db: &GraphDb, repo_name: &str) -> Result<Packages> {
    let identities = graph_db.find_project_identities(repo_name).await?;
    let packages = identities.iter();
    let packages = packages.filter_map(|p| NpmPackage::of(&p.fqn, &p.file_path, &p.given_names));
    Ok(Packages(packages.collect()))
}

/// The name of the type that `entity` is, or is a part of: `Motor(Extra)` is one
/// of the class `Motor` of Objective-C.
fn type_name(entity: &ResolutionEntity) -> &str {
    match entity.kind {
        EntityKind::ObjcCategory => &entity.fqn,
        _ => &entity.name,
    }
}

fn is_rust(entity: &ResolutionEntity) -> bool {
    entity.file_path.ends_with(".rs")
}

/// What files refer to each other by: names, and the JavaScript, TypeScript
/// and Python modules, each by the last segment of the path importing it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Mentioned {
    names: BTreeSet<String>,
    modules: BTreeSet<String>,
    /// The types whose values have other methods, by their languages and names:
    /// a call may tell the type by the name of the variable alone, `price_rules`
    /// or `priceRules` for `PriceRules` (issues #308, #313).
    values: BTreeSet<(LanguageFamily, String)>,
}

impl Mentioned {
    fn is_empty(&self) -> bool {
        self.names.is_empty() && self.modules.is_empty() && self.values.is_empty()
    }

    fn meets(&self, other: &Self) -> bool {
        !self.names.is_disjoint(&other.names)
            || !self.modules.is_disjoint(&other.modules)
            || !self.values.is_disjoint(&other.values)
    }

    /// Those of `self` that are not in `other`, which they join.
    fn joining(mut self, other: &mut Self) -> Self {
        self.names.retain(|name| other.names.insert(name.clone()));
        let modules = &mut other.modules;
        self.modules.retain(|name| modules.insert(name.clone()));
        self.values.retain(|of| other.values.insert(of.clone()));
        self
    }
}

/// What the files of `entities` give from what is `rebased`, which it joins:
/// a type names its supertypes, so a chain is followed without the graph,
/// where the edges into a removed type are gone and those into an added one
/// are yet to be created. So does a module the names it has from others.
fn given_from<'a>(
    entities: impl Iterator<Item = &'a ResolutionEntity>,
    packages: &Packages,
    rebased: &mut Mentioned,
) -> Mentioned {
    let mut given: Vec<Given> = entities
        .flat_map(|entity| given_by(entity, packages))
        .collect();
    let mut from = Mentioned::default();
    loop {
        let (made, others): (Vec<Given>, Vec<Given>) =
            given.into_iter().partition(|given| given.of.meets(rebased));
        if made.is_empty() {
            return from;
        }
        for made in made {
            let new = made.what.joining(rebased);
            from.names.extend(new.names);
            from.modules.extend(new.modules);
            from.values.extend(new.values);
        }
        given = others;
    }
}

/// The declarations a run changed, as the other files refer to them.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ChangedDeclarations {
    /// The names declared by an added, removed or modified declaration, and
    /// the modules added, removed or exporting something else by default or
    /// from another one.
    mentioned: Mentioned,
    /// Those that others give something from: the types added, removed, with
    /// other supertypes, or a Python class with another constructor; the
    /// modules, and what a JavaScript, TypeScript, Python or Rust file
    /// declares, which others may give another name.
    rebased: Mentioned,
    /// The npm packages declared, or no longer: a specifier starting with one
    /// names another module.
    packages: BTreeSet<String>,
    /// The files of the modules that are no longer what they were for those
    /// importing them, until their names are known ([`Packages`]).
    changed_modules: BTreeSet<String>,
    /// The names of the source files compiled with a file including others
    /// than before, or that were: they can call other `static` functions
    /// (issue #200).
    compiled: BTreeSet<String>,
    /// The Rust files compiled in other crates than before: their code means
    /// other declarations, and other files may use theirs or no longer (issue
    /// #297).
    compiled_otherwise: BTreeSet<String>,
    /// Whether the C# files are divided into other projects than before
    /// ([`DeclaredBefore::has_other_csharp_projects`]).
    csharp_projects: bool,
    /// Whether a Rust file re-exports something else, until what its paths
    /// lead to is known ([`elsewhere`]).
    reexports: bool,
    /// The traits a Rust file implements, or no longer, for any type or for a
    /// primitive one, until the methods they give it are known
    /// ([`default_methods`]).
    traits_of_any: BTreeSet<String>,
    brought: Brought,
}

impl ChangedDeclarations {
    /// What differs between what the files of a run declared `before` it and
    /// `after` it.
    pub(crate) fn between(before: &BTreeSet<Declaration>, after: &BTreeSet<Declaration>) -> Self {
        let mut changed = Self::default();
        changed.add_modules(before, after);
        changed.packages = {
            let (before, after) = (packages_of(before), packages_of(after));
            let changed = before.symmetric_difference(&after);
            changed.map(|(name, ..)| name.to_string()).collect()
        };
        for declaration in before.symmetric_difference(after) {
            changed.add(declaration);
        }
        let types = [before, after].map(types_of);
        for (name, [file, ..]) in types[0].symmetric_difference(&types[1]) {
            changed.rebase_values(name, LanguageFamily::of_file(file));
        }
        let facts = |declarations: &BTreeSet<Declaration>| -> BTreeSet<String> {
            let facts = declarations.iter().flat_map(|found| &found.rust_facts);
            facts.cloned().collect()
        };
        for fact in facts(before).symmetric_difference(&facts(after)) {
            if is_reexport(fact) {
                changed.reexports = true;
            } else {
                changed.add_fact(fact);
            }
        }
        changed
    }

    /// Whether only the other Rust files tell some of what changed.
    fn needs_rust_files(&self) -> bool {
        self.reexports || !self.traits_of_any.is_empty()
    }

    /// Record what the files of the run, which declared `before` and declare
    /// `after`, change through the others of the index, `rust` being all of
    /// them as the run left them.
    fn follow_rust_files(
        &mut self,
        rust: &RustFiles,
        before: &BTreeSet<Declaration>,
        after: &BTreeSet<Declaration>,
        after_unfinished_run: bool,
    ) {
        let traits = std::mem::take(&mut self.traits_of_any);
        self.mentioned.names.extend(default_methods(rust, &traits));
        if std::mem::take(&mut self.reexports) {
            self.follow_reexports(elsewhere(rust, before, after, after_unfinished_run));
        }
    }

    /// Record what the re-exports of the Rust files lead to otherwise.
    fn follow_reexports(&mut self, elsewhere: Elsewhere) {
        self.mentioned.names.extend(elsewhere.names);
        for name in &elsewhere.types {
            self.rebase_values(name, Some(LanguageFamily::Rust));
        }
        self.brought = elsewhere.brought;
    }

    /// Record the names whose type is no longer what `before` told, as `after`
    /// tells it: another one, or one another import brings (issue #235).
    fn add_told_types(&mut self, before: &[ToldTypes], after: &[ToldTypes]) {
        let (before, after) = (facts_by_name(before), facts_by_name(after));
        for ((file, _, fact), _, names) in before.symmetric_difference(&after) {
            // `::Engine=Motor` in C++: what `engine` is changes too.
            let family = LanguageFamily::of_file(file);
            let is_type = fact.starts_with(OF_FILE) && family == Some(LanguageFamily::C);
            for name in names {
                self.rebase_values(name, family.filter(|_| is_type));
            }
        }
    }

    /// Record the types whose supertypes were edited, `declared` being the names
    /// among those added that a type of the repository or of a library has.
    fn add_supertype_edits(&mut self, edits: SupertypeEdits, declared: &HashSet<String>) {
        for ((file, name), edit) in edits {
            if edit.removed || edit.added.iter().any(|name| declared.contains(name)) {
                self.rebase_type(&name, &file);
            }
        }
    }

    /// What changed for others once the types of `entities` are linked: those
    /// with a supertype that is one of `before` by its name, and another one
    /// `after`. What is `rebased` is known already.
    fn to_homonyms(
        before: &Supertypes,
        after: &Supertypes,
        entities: &[ResolutionEntity],
        rebased: &Mentioned,
    ) -> Self {
        let none = BTreeSet::new();
        let mut changed = Self::default();
        for entity in entities {
            let key = (entity.file_path.clone(), entity.fqn.clone());
            let Some(before) = before.get(&key) else {
                continue;
            };
            let written = supertypes_of(entity).names;
            let kept = before.iter().map(|supertype| &supertype.name);
            let kept: BTreeSet<&String> = kept.filter(|name| written.contains(*name)).collect();
            let of_kept = |all: &BTreeSet<Supertype>| -> BTreeSet<Supertype> {
                let all = all
                    .iter()
                    .filter(|supertype| kept.contains(&supertype.name));
                all.cloned().collect()
            };
            let name = type_name(entity);
            let family = LanguageFamily::of_file(&entity.file_path);
            let is_known =
                family.is_some_and(|it| rebased.values.contains(&(it, name.to_string())));
            if !is_known && of_kept(before) != of_kept(after.get(&key).unwrap_or(&none)) {
                changed.rebase_type(name, &entity.file_path);
            }
        }
        changed
    }

    /// Record that a Rust file no longer says `fact`, or says it now
    /// ([`crate::models::RustFileFacts::persisted`]).
    fn add_fact(&mut self, fact: &str) {
        let rust = Some(LanguageFamily::Rust);
        let (given, told) = fact.split_once('=').unwrap_or((fact, ""));
        match told.split_once(" for ") {
            // A type has a trait, or no longer.
            Some((of_trait, of_type)) if given.is_empty() => {
                names_of_path(of_type).for_each(|name| self.rebase_values(name, rust));
                // Others call the methods of `str` or of any type without
                // naming it.
                if !simple_name(of_type).starts_with(char::is_uppercase) {
                    let traits = names_of_path(of_trait).map(str::to_string);
                    self.traits_of_any.extend(traits);
                }
            }
            // A method of that block is mentioned by its own name.
            Some((_, of_type)) => names_of_path(of_type).for_each(|name| self.rebase(name)),
            None if given.ends_with(USED_AS) => {
                names_of_path(given).for_each(|name| self.rebase_values(name, rust));
            }
            None => {}
        }
        self.mentioned.names.extend(names_of_fact(fact));
    }

    /// Record the Rust files that other roots lead to `after` the run than
    /// `before` it, with what those `reindexed` declare.
    fn add_compiled_otherwise(
        &mut self,
        before: &RootsOfFiles,
        after: &RootsOfFiles,
        reindexed: &[ResolutionEntity],
    ) {
        let files = before.keys().chain(after.keys());
        let files = files.filter(|file| before.get(*file) != after.get(*file));
        self.compiled_otherwise = files.cloned().collect();
        for name in names_declared_in(&self.compiled_otherwise, reindexed) {
            self.rebase(&name);
        }
    }

    /// Record the modules that `before` and `after` tell to be no longer what
    /// they were for those importing them.
    fn add_modules(&mut self, before: &BTreeSet<Declaration>, after: &BTreeSet<Declaration>) {
        let changed = before.symmetric_difference(after);
        let changed: HashSet<(&str, &str)> = changed
            .map(|declared| (declared.file_path.as_str(), declared.name.as_str()))
            .collect();
        let (before, after) = (modules_of(before), modules_of(after));
        for file in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
            let none = OfModule::default();
            let was = before.get(file).unwrap_or(&none);
            let is = after.get(file).unwrap_or(&none);
            let mut is_changed = !before.contains_key(file)
                || !after.contains_key(file)
                || was.default_exports != is.default_exports;
            let mut defaults = was.default_exports.iter().chain(&is.default_exports);
            is_changed |= defaults.any(|name| changed.contains(&(*file, *name)))
                || changed.contains(&(*file, DEFAULT_EXPORT));
            let given: BTreeSet<&&str> = was.given.keys().chain(is.given.keys()).collect();
            for name in given {
                if was.given.get(name) == is.given.get(name) {
                    continue;
                }
                if matches!(*name, WHOLE_MODULE | DEFAULT_EXPORT) {
                    is_changed = true;
                } else {
                    self.rebase_values(given::called_as(name), LanguageFamily::of_file(file));
                }
            }
            if is_changed {
                self.changed_modules.insert(file.to_string());
            }
        }
    }

    /// Record what the changed modules are imported by.
    fn name_modules(&mut self, packages: &Packages) {
        for file in std::mem::take(&mut self.changed_modules) {
            let segments = packages.segments_of(&file);
            self.rebased.modules.extend(segments.iter().cloned());
            self.mentioned.modules.extend(segments);
        }
    }

    /// Complete `compiled` with what includes them or is included by them, at
    /// any depth, `included` being what each file includes (issue #212).
    fn follow_included(&mut self, included: &[(String, Vec<String>)]) {
        let mut others: Vec<&(String, Vec<String>)> = included.iter().collect();
        loop {
            let (compiled, rest): (Vec<_>, Vec<_>) =
                others.into_iter().partition(|(file, sources)| {
                    self.compiled.contains(file_name(file))
                        || sources
                            .iter()
                            .any(|source| self.compiled.contains(file_name(source)))
                });
            if compiled.is_empty() {
                return;
            }
            for (file, sources) in compiled {
                self.compiled.insert(file_name(file).to_string());
                self.add_compiled(sources);
            }
            others = rest;
        }
    }

    fn add_compiled(&mut self, sources: &[String]) {
        self.compiled
            .extend(sources.iter().map(|source| file_name(source).to_string()));
    }

    fn add(&mut self, declaration: &Declaration) {
        if !declaration.included_sources.is_empty() {
            let file = file_name(&declaration.file_path).to_string();
            self.compiled.insert(file);
            self.add_compiled(&declaration.included_sources);
        }
        let kind = declaration.kind.as_str();
        if declaration.name.is_empty()
            || UNREFERRED_KINDS.contains(&kind)
            || PROSE_KINDS.contains(&kind)
        {
            return;
        }
        if kind == VCL_FILE_KIND {
            // A file is declared under its path, which the `include` naming
            // it may write otherwise, but for the file name (issue #203).
            // Nothing refers to the `include` itself.
            let path = declaration.file_path.as_str();
            let is_file = declaration
                .fqn
                .strip_suffix(path)
                .is_some_and(|scope| scope.ends_with(':'));
            if is_file {
                let name = path.rsplit('/').next().map(str::to_string);
                self.mentioned.names.extend(name);
            }
            return;
        }
        if kind.starts_with(K8S_KINDS)
            && let Some((_, resource)) = declaration.name.split_once(' ')
        {
            // `Service web`, which the others write as `web`.
            self.mentioned.names.insert(resource.to_string());
            return;
        }
        let family = LanguageFamily::of_file(&declaration.file_path);
        if !is_named(&declaration.name, &declaration.file_path) {
            return;
        }
        if declaration.name == PYTHON_CONSTRUCTOR
            && let Some((class, _)) = declaration.fqn.rsplit_once('.')
        {
            self.rebase(class.rsplit('.').next().unwrap_or(class));
        }
        // Whatever these files declare may be given another name.
        let may_be_renamed = matches!(
            family,
            Some(LanguageFamily::JavaScript | LanguageFamily::Python | LanguageFamily::Rust)
        );
        if kind == OBJC_CATEGORY_KIND {
            // `Motor(Extra)` is a part of the class `Motor`.
            return self.rebase(&declaration.fqn);
        }
        if TYPE_KINDS.contains(&kind) || may_be_renamed {
            self.rebase(&declaration.name);
        }
        if kind == OBJC_PROPERTY_KIND {
            let mut letters = declaration.name.chars();
            let first = letters.next().map(|first| first.to_uppercase());
            let setter: String = first.into_iter().flatten().chain(letters).collect();
            let accessors = [format!("set{setter}"), format!("_{}", declaration.name)];
            self.mentioned.names.extend(accessors);
        }
        self.mentioned.names.insert(declaration.name.clone());
    }

    /// Record that what the type `name` inherits changed: the files naming it
    /// are bound again, and those naming a subtype.
    fn rebase(&mut self, name: &str) {
        self.mentioned.names.insert(name.to_string());
        self.rebased.names.insert(name.to_string());
    }

    /// Record that the type `name` of `file` has other supertypes.
    fn rebase_type(&mut self, name: &str, file: &str) {
        if is_unnamed_export(name, file) {
            self.changed_modules.insert(file.to_string());
        } else if is_named(name, file) {
            self.rebase_values(name, LanguageFamily::of_file(file));
        }
    }

    /// Record that the values of the type `name` have other methods: the files of
    /// its `family` of languages naming one after it are bound again too.
    fn rebase_values(&mut self, name: &str, family: Option<LanguageFamily>) {
        self.rebase(name);
        if let Some(family) = family {
            let values = (family, name.to_string());
            self.mentioned.values.insert(values.clone());
            self.rebased.values.insert(values);
        }
    }

    fn is_empty(&self) -> bool {
        self.mentioned.is_empty()
            && self.changed_modules.is_empty()
            && self.packages.is_empty()
            && self.compiled.is_empty()
            && self.compiled_otherwise.is_empty()
            && !self.csharp_projects
            && !self.needs_rust_files()
            && self.brought.is_empty()
    }
}

/// The names that those of `entities` in `files` have.
fn names_declared_in(files: &BTreeSet<String>, entities: &[ResolutionEntity]) -> BTreeSet<String> {
    let declared = entities.iter().filter(|e| files.contains(&e.file_path));
    let names = declared.map(|entity| &entity.name);
    names
        .filter(|name| !name.starts_with('<'))
        .cloned()
        .collect()
}

/// A fact with where it is told, what the names it holds are imported as, and
/// the names other files read it by.
type ToldFact<'a> = ((&'a str, &'a str, &'a str), BTreeSet<&'a str>, Vec<String>);

/// What `told` says of the type of each name.
fn facts_by_name(told: &[ToldTypes]) -> BTreeSet<ToldFact<'_>> {
    let mut of_files: HashMap<&str, Vec<&str>> = HashMap::new();
    for entity in told {
        let facts = entity.facts.iter().map(String::as_str);
        let imports = facts.filter(|fact| is_import(fact));
        of_files
            .entry(&entity.file_path)
            .or_default()
            .extend(imports);
    }
    let mut facts = BTreeSet::new();
    for entity in told {
        for fact in entity.facts.iter().filter(|fact| !is_import(fact)) {
            let root = root_of(fact.split_once('=').map_or("", |(_, told)| told));
            let imports = of_files[entity.file_path.as_str()].iter().copied();
            facts.insert((
                (
                    entity.file_path.as_str(),
                    entity.fqn.as_str(),
                    fact.as_str(),
                ),
                imports_naming(imports, root),
                names_told(fact, &entity.name, is_jvm(&entity.file_path)),
            ));
        }
    }
    facts
}

fn is_jvm(file: &str) -> bool {
    LanguageFamily::of_file(file) == Some(LanguageFamily::Jvm)
}

/// What a JavaScript, TypeScript or Python file is for those importing it.
#[derive(Debug, Default)]
struct OfModule<'a> {
    default_exports: BTreeSet<&'a str>,
    /// What it gives that others declare: the paths of each name, in order.
    given: BTreeMap<&'a str, Vec<&'a str>>,
}

/// Whether others know what `file` declares as `name` by that name: `<module>`
/// stands for the file, `<anonymous>` for an object written where it is used, and
/// `default` for the export of a module ([`ChangedDeclarations::add_modules`]).
fn is_named(name: &str, file: &str) -> bool {
    !name.starts_with('<') && !is_unnamed_export(name, file)
}

/// The names of the types that `declarations` hold, and those a module gives the
/// ones it takes from another, each with what tells it from another type. Those
/// of Rust are left out: a value has the methods its `impl` blocks give it.
fn types_of(declarations: &BTreeSet<Declaration>) -> BTreeSet<(&str, [&str; 5])> {
    let types = declarations.iter().filter(|declared| {
        let is_type = TYPE_KINDS.contains(&declared.kind.as_str());
        (is_type || !declared.alias_module_path.is_empty()) && !declared.file_path.ends_with(".rs")
    });
    let types = types.filter(|declared| is_named(&declared.name, &declared.file_path));
    types
        .map(|declared| {
            // As in [`type_name`].
            let name = match declared.kind.as_str() {
                OBJC_CATEGORY_KIND => &declared.fqn,
                _ => &declared.name,
            };
            let told = [
                &declared.file_path,
                &declared.fqn,
                &declared.kind,
                &declared.alias_module_path,
                &declared.original_export_name,
            ];
            (name.as_str(), told.map(String::as_str))
        })
        .collect()
}

/// The modules `declarations` tell of, by their files.
fn modules_of(declarations: &BTreeSet<Declaration>) -> BTreeMap<&str, OfModule<'_>> {
    let mut modules: BTreeMap<&str, OfModule<'_>> = BTreeMap::new();
    for declared in declarations {
        let family = LanguageFamily::of_file(&declared.file_path);
        if !matches!(
            family,
            Some(LanguageFamily::JavaScript | LanguageFamily::Python)
        ) {
            continue;
        }
        let module = modules.entry(&declared.file_path).or_default();
        let default = Some(declared.default_export.as_str());
        module
            .default_exports
            .extend(default.filter(|name| !name.is_empty()));
        let given = declared.given_names.iter();
        for (name, path) in given.filter_map(|given| given.split_once('=')) {
            module.given.entry(name).or_default().push(path);
        }
    }
    modules
}

/// The npm packages `declarations` hold, by the name they are imported with:
/// those a manifest is of, with what it opens them with, and those it depends
/// on.
fn packages_of(declarations: &BTreeSet<Declaration>) -> BTreeSet<(&str, &str, &[String])> {
    let packages = declarations.iter().filter_map(|declared| {
        let name = imported_package(&declared.fqn, &declared.given_names)?;
        Some((name, declared.file_path.as_str(), &declared.given_names[..]))
    });
    packages.collect()
}

/// The names a file affected by `fact`, one a Rust file recorded for the
/// calls of others ([`crate::models::RustFileFacts::persisted`]), may
/// mention.
fn names_of_fact(fact: &str) -> Vec<String> {
    let mut names = Vec::new();
    for path in fact.split('=').flat_map(|side| side.split(" for ")) {
        // `c rs_add=qa::rs_add`: the language it is exported to aside.
        let path = path.rsplit(' ').next().unwrap_or(path);
        names.extend(names_of_path(path).map(str::to_string));
    }
    names
}

/// The name each alternative of the path of a Rust fact ends with: that of the
/// module a glob brings in the names of (`qa::prelude::*`) or that of the type
/// whose values are used as others (`qa::store::Disk::&`), and none for any
/// type (`*`).
fn names_of_path(path: &str) -> impl Iterator<Item = &str> {
    path.split(OR).filter_map(|path| {
        let mut segments = path.rsplit("::");
        match segments.next()? {
            "" => None,
            "*" | "&" => segments.next(),
            name => Some(name),
        }
    })
}

/// The names of the default methods that the files of `rust` declare in the
/// `traits`: what an `impl` block gives its type without writing it.
fn default_methods(rust: &RustFiles, traits: &BTreeSet<String>) -> BTreeSet<String> {
    let facts = rust.files.iter().map(|found| &found.file.facts);
    let facts = facts.flat_map(|facts| &facts.trait_methods);
    let methods = facts.filter_map(|fact| fact.split_once('='));
    let of_traits = methods.filter(|(method, told)| {
        !method.is_empty() && !told.contains(" for ") && traits.contains(simple_name(told))
    });
    let names = of_traits.map(|(method, _)| simple_name(method).to_string());
    names.collect()
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// How the files referring to [`ChangedDeclarations`] are told from others.
struct Mentions<'a> {
    /// The longest identifier of each changed name: a name may hold other
    /// characters (`btn-primary`, `~Pump`).
    words: HashSet<&'a str>,
    /// The names holding no identifier (puppeteer's `$`), and those of the
    /// packages.
    symbols: Vec<&'a str>,
    modules: &'a BTreeSet<String>,
    values: BTreeMap<LanguageFamily, HashSet<&'a str>>,
    compiled: &'a BTreeSet<String>,
    compiled_otherwise: &'a BTreeSet<String>,
    csharp_projects: bool,
    brought: &'a Brought,
}

impl<'a> Mentions<'a> {
    fn of(changed: &'a ChangedDeclarations) -> Self {
        let mut words = HashSet::new();
        let mut symbols: Vec<&str> = changed.packages.iter().map(String::as_str).collect();
        for name in &changed.mentioned.names {
            match identifiers(name).max_by_key(|word| word.len()) {
                Some(word) => {
                    words.insert(word);
                }
                None => symbols.push(name.as_str()),
            }
        }
        let mut values: BTreeMap<LanguageFamily, HashSet<&str>> = BTreeMap::new();
        for (family, name) in &changed.mentioned.values {
            values.entry(*family).or_default().insert(name);
        }
        Self {
            words,
            symbols,
            modules: &changed.mentioned.modules,
            values,
            compiled: &changed.compiled,
            compiled_otherwise: &changed.compiled_otherwise,
            csharp_projects: changed.csharp_projects,
            brought: &changed.brought,
        }
    }

    /// Whether `text`, the content of `file` (repo-relative), mentions a
    /// changed name or a value of a changed type, or imports a changed module,
    /// or is compiled with other files or in other crates, or is one of C# when
    /// its projects changed.
    fn found_in(&self, text: &str, file: &str) -> bool {
        self.compiled.contains(file_name(file))
            || self.compiled_otherwise.contains(file)
            || (self.csharp_projects
                && LanguageFamily::of_file(file) == Some(LanguageFamily::CSharp))
            || identifiers(text).any(|word| self.words.contains(word))
            || self.symbols.iter().any(|symbol| text.contains(symbol))
            || (!self.modules.is_empty() && self.imported_by(text, file))
            || self.has_value_in(text, file)
            || self.brought.is_used_in(text, file)
    }

    /// Whether `text`, the content of `file`, has a name the resolver takes for
    /// that of a value of one of the types.
    fn has_value_in(&self, text: &str, file: &str) -> bool {
        let family = LanguageFamily::of_file(file);
        let changed = family.and_then(|family| self.values.get(&family));
        changed.is_some_and(|changed| {
            let types = identifiers(text).flat_map(|word| types_named_after(word, file));
            types
                .into_iter()
                .any(|name| changed.contains(name.as_str()))
        })
    }

    /// Whether `text`, the content of `file`, imports a changed module.
    fn imported_by(&self, text: &str, file: &str) -> bool {
        match LanguageFamily::of_file(file) {
            Some(LanguageFamily::JavaScript) => module_specifiers(text).any(|specifier| {
                self.modules
                    .contains(&segment_of_specifier(file, specifier))
            }),
            // The packages around it are named by dots (`from . import db`).
            Some(LanguageFamily::Python) => {
                identifiers(text).any(|word| self.modules.contains(word))
                    || (text.contains("from .")
                        && file
                            .split('/')
                            .any(|segment| self.modules.contains(segment)))
            }
            _ => false,
        }
    }
}

/// The identifiers of `text`, whatever its language: a `$` separates them,
/// since it starts a variable in a template (`"$BASE/items"`).
fn identifiers(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
}

/// What may be a module specifier among the quoted parts of `text`
/// (`"./a.js"`, `'@/lib'`).
fn module_specifiers(text: &str) -> impl Iterator<Item = &str> {
    ['"', '\'', '`'].into_iter().flat_map(move |quote| {
        let quoted = text.split(quote);
        quoted.filter(|quoted| !quoted.is_empty() && !quoted.contains(['\n', ' ', '(']))
    })
}

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| extensions.contains(&ext))
}

/// The files a run left as they were, and how it parses.
pub(crate) struct UnchangedFiles<'a> {
    pub(crate) paths: &'a [PathBuf],
    pub(crate) state: &'a IndexState,
    pub(crate) parse_cfg: ParseConfig,
    pub(crate) threads: usize,
}

impl UnchangedFiles<'_> {
    /// The files that none of `entities` is of.
    fn without_those_of(&self, entities: &[ResolutionEntity]) -> Vec<PathBuf> {
        let read: HashSet<&str> = entities.iter().map(|e| e.file_path.as_str()).collect();
        let root = &self.parse_cfg.repo_root;
        let others = self.paths.iter();
        let others = others.filter(|path| !read.contains(to_repo_relative(path, root).as_str()));
        others.cloned().collect()
    }

    fn only<'a>(&'a self, paths: &'a [PathBuf]) -> UnchangedFiles<'a> {
        UnchangedFiles {
            paths,
            state: self.state,
            parse_cfg: self.parse_cfg.clone(),
            threads: self.threads,
        }
    }
}

/// The binding again of the references of the files that a run left as they
/// were, by what those it indexed declared `before`.
pub(crate) struct Rebinding<'a> {
    pub(crate) before: &'a DeclaredBefore,
    pub(crate) unchanged: UnchangedFiles<'a>,
}

impl Rebinding<'_> {
    /// The unchanged files to bind again, `reindexed` being the entities the run
    /// indexed.
    pub(crate) async fn rebind(
        &self,
        reindexed: &[ResolutionEntity],
        graph_db: &GraphDb,
        cfg: &Config,
    ) -> Result<Rebound> {
        let changed = self.before.changed_by(reindexed, graph_db, cfg).await?;
        if changed.is_empty() {
            return Ok(Rebound::default());
        }
        let packages = packages_in(graph_db, &cfg.repo_name).await?;
        referring_to(changed, reindexed, &packages, &self.unchanged).await
    }

    /// The entities of the other unchanged files to bind again, once the edges of
    /// `entities`, those the run indexed and those of the files of `rebound`, are
    /// stored: a supertype written as before may be another one of its name, which
    /// its edge alone tells.
    pub(crate) async fn rebind_to_homonyms(
        &self,
        entities: &[ResolutionEntity],
        rebound: &Rebound,
        graph_db: &GraphDb,
        cfg: &Config,
    ) -> Result<Vec<ResolutionEntity>> {
        let before = &self.before.supertypes;
        let files: BTreeSet<&String> = before.keys().map(|(file, _)| file).collect();
        let files: Vec<String> = files.into_iter().cloned().collect();
        let repo_name = &cfg.repo_name;
        let after = graph_db.supertypes_in_files(repo_name, &files).await?;
        let known = &rebound.rebased;
        let changed = ChangedDeclarations::to_homonyms(before, &after, entities, known);
        if changed.is_empty() {
            return Ok(Vec::new());
        }
        let others = self.unchanged.without_those_of(entities);
        let others = self.unchanged.only(&others);
        let packages = packages_in(graph_db, repo_name).await?;
        let rebound = referring_to(changed, entities, &packages, &others).await?;
        Ok(rebound.entities)
    }
}

/// The unchanged files referring to what the run `changed`, `reindexed` being
/// the entities it indexed.
async fn referring_to(
    mut changed: ChangedDeclarations,
    reindexed: &[ResolutionEntity],
    packages: &Packages,
    unchanged: &UnchangedFiles<'_>,
) -> Result<Rebound> {
    changed.name_modules(packages);
    let compiled_otherwise = changed.compiled_otherwise.clone();
    let mut rebased = std::mem::take(&mut changed.rebased);
    let mut others: Vec<PathBuf> = unchanged
        .paths
        .iter()
        .filter(|path| !has_extension(path, UNREFERRING_EXTENSIONS))
        .cloned()
        .collect();
    let mut entities = Vec::new();
    let mut read = 0;
    while !changed.is_empty() && !others.is_empty() {
        let root = unchanged.parse_cfg.repo_root.clone();
        let (files, rest) =
            tokio::task::spawn_blocking(move || files_mentioning(others, &changed, &root)).await?;
        others = rest;
        read += files.len();
        let mut declared = Mentioned::default();
        if !files.is_empty() {
            let parsed = parse_unchanged(files, unchanged).await?;
            declared.names = names_declared_in(&compiled_otherwise, &parsed);
            entities.extend(parsed);
        }
        let declared = declared.joining(&mut rebased);
        // What these files give from it is something else too.
        let entities = reindexed.iter().chain(&entities);
        let mut mentioned = given_from(entities, packages, &mut rebased);
        mentioned.names.extend(declared.names);
        changed = ChangedDeclarations {
            mentioned,
            ..ChangedDeclarations::default()
        };
    }
    if read > 0 {
        info!(
            "Binding again the references of {read} unchanged file(s) mentioning a changed declaration"
        );
    }
    Ok(Rebound { entities, rebased })
}

/// Once the references of `entities`, those of the unchanged files a run
/// binds again, are resolved: leave in their `relationships` only the edges
/// the graph does not hold, and delete those it holds that they no longer
/// make.
pub(crate) async fn keep_new_edges(
    entities: &mut [ResolutionEntity],
    graph_db: &GraphDb,
) -> Result<()> {
    let sources: Vec<Uuid> = entities.iter().map(|entity| entity.uuid).collect();
    let stored = graph_db.edges_from(&sources).await?;
    let unbound = keep_unstored(entities, stored);
    info!(
        "Unchanged files: {} edge(s) to create, {} to delete",
        entities
            .iter()
            .map(|e| e.relationships.len())
            .sum::<usize>(),
        unbound.len()
    );
    graph_db.delete_edges(&unbound).await
}

/// Drop from the `relationships` of `entities` those among `stored`, and
/// return the stored ones bound by name that they do not hold. The traits a
/// Rust type implements are not among them: they are linked from the files
/// of its `impl` blocks (issue #198).
fn keep_unstored(
    entities: &mut [ResolutionEntity],
    stored: HashSet<StoredEdge>,
) -> Vec<StoredEdge> {
    let mut unbound: HashMap<(Uuid, String, Uuid), StoredEdge> = stored
        .into_iter()
        .map(|edge| ((edge.source, edge.rel_type.clone(), edge.target), edge))
        .collect();
    let mut rust_sources = HashSet::new();
    for entity in entities {
        let source = entity.uuid;
        if is_rust(entity) {
            rust_sources.insert(source);
        }
        entity
            .relationships
            .retain(|(target, rel_type): &(Uuid, RelationshipType)| {
                unbound
                    .remove(&(source, rel_type.to_string(), *target))
                    .is_none()
            });
    }
    unbound
        .into_values()
        .filter(|edge| !UNNAMED_EDGES.contains(&edge.rel_type.as_str()))
        .filter(|edge| edge.rel_type != "IMPLEMENTS" || !rust_sources.contains(&edge.source))
        .collect()
}

/// The `candidates` mentioning what `changed`, and the others.
fn files_mentioning(
    candidates: Vec<PathBuf>,
    changed: &ChangedDeclarations,
    repo_root: &Path,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mentions = Mentions::of(changed);
    candidates.into_par_iter().partition(|path| {
        let file = to_repo_relative(path, repo_root);
        read_source(path).is_ok_and(|text| mentions.found_in(&text, &file))
    })
}

/// The entities of `files`, as the graph holds them. A file edited since it
/// was classified is left to the next run.
async fn parse_unchanged(
    files: Vec<PathBuf>,
    unchanged: &UnchangedFiles<'_>,
) -> Result<Vec<ResolutionEntity>> {
    let state = unchanged.state;
    let threads = unchanged.threads;
    let parse_cfg = unchanged.parse_cfg.clone();
    let repo_root = parse_cfg.repo_root.clone();
    let read_hashes: Arc<Mutex<ReadHashes>> = Arc::default();
    let sink = Arc::clone(&read_hashes);
    let on_file_read: FileReadCallback = Arc::new(move |path: &Path, hash: String| {
        sink.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(path.to_path_buf(), hash);
    });
    let (tx, mut rx) = mpsc::channel::<ParsedEntity>(1024);
    let parsing = tokio::task::spawn_blocking(move || {
        let callbacks = ParseCallbacks {
            on_file_read: Some(on_file_read),
            ..ParseCallbacks::default()
        };
        parse_files_stream(&files, &parse_cfg, tx, threads, Some(callbacks));
    });
    let mut entities = Vec::new();
    while let Some(entity) = rx.recv().await {
        entities.push(ResolutionEntity::from(&entity));
    }
    parsing.await?;
    let as_indexed: HashSet<String> = read_hashes
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|(path, hash)| (to_repo_relative(path, &repo_root), hash))
        .filter(|(file, hash)| state.file_hashes.get(file) == Some(*hash))
        .map(|(file, _)| file)
        .collect();
    entities.retain(|entity| as_indexed.contains(&entity.file_path));
    Ok(entities)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ImportScope, ReferenceIntent};
    use crate::pipeline::parser::test_utils::parse_repo;

    fn declaration(file: &str, fqn: &str, kind: &str, signature: &str) -> Declaration {
        Declaration {
            file_path: file.to_string(),
            fqn: fqn.to_string(),
            name: fqn.rsplit(['.', ':']).next().unwrap_or(fqn).to_string(),
            kind: kind.to_string(),
            signature: signature.to_string(),
            internal_linkage: false,
            is_test_context: false,
            included_sources: Vec::new(),
            rust_facts: Vec::new(),
            default_export: String::new(),
            alias_module_path: String::new(),
            original_export_name: String::new(),
            given_names: Vec::new(),
            is_local: false,
            owner: String::new(),
            place: 0,
        }
    }

    fn changed(before: &[Declaration], after: &[Declaration]) -> ChangedDeclarations {
        let mut changed = ChangedDeclarations::between(
            &before.iter().cloned().collect(),
            &after.iter().cloned().collect(),
        );
        changed.name_modules(&Packages::default());
        changed
    }

    fn names(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn mentions(changed: &ChangedDeclarations, file: &str, text: &str) -> bool {
        Mentions::of(changed).found_in(text, file)
    }

    /// The first entity of a Rust file that says `facts`.
    fn saying(facts: &[&str]) -> Declaration {
        Declaration {
            rust_facts: facts.iter().map(|fact| fact.to_string()).collect(),
            ..declaration("src/a.rs", "qa::a::first", "rust_function", "()")
        }
    }

    /// Issues #192 and #193: a declaration added, removed, moved to another
    /// file or with another signature changed its name; an unchanged one, or
    /// one whose body alone was edited, did not.
    #[test]
    fn changed_names_are_those_declared_otherwise() {
        let keep = declaration("a.py", "keep", "python_function", "(x)");
        let old = declaration("a.py", "helper", "python_function", "(x)");
        let new = declaration("a.py", "helper", "python_function", "(x, y=2)");
        let moved = declaration("b.py", "helper", "python_function", "(x)");
        let made_static = Declaration {
            internal_linkage: true,
            ..old.clone()
        };
        let route = declaration("a.py", "GET /items", "http_endpoint", "");
        // Named as many a file is, but by no code (issue #309).
        let plugin = declaration("build.gradle.kts", "java", "build_plugin", "");
        let task = declaration("build.gradle.kts", "helper", "build_task", "");
        let helper = BTreeSet::from(["helper".to_string()]);
        let none =
            |before: &[Declaration], after: &[Declaration]| changed(before, after).is_empty();
        assert!(none(
            &[keep.clone(), old.clone()],
            &[old.clone(), keep.clone()]
        ));
        let heading = declaration("README.md", "helper", "markdown_section", "");
        let after = [keep.clone(), route, plugin, task, heading];
        assert!(none(std::slice::from_ref(&keep), &after));
        for after in [vec![], vec![new], vec![moved], vec![made_static]] {
            let changed = changed(std::slice::from_ref(&old), &after);
            assert_eq!(changed.mentioned.names, helper);
        }
        // Handed over by a function alone.
        let made_local = Declaration {
            is_local: true,
            ..old.clone()
        };
        let local = changed(std::slice::from_ref(&old), &[made_local]);
        assert_eq!(local.mentioned.names, helper);
        assert_eq!(changed(&[], &[old]).mentioned.names, helper);
    }

    /// The name of a Kubernetes resource starts with its kind, which those
    /// using it do not write beside it.
    #[test]
    fn a_kubernetes_resource_is_mentioned_by_its_own_name() {
        let service = Declaration {
            name: "Service web".to_string(),
            ..declaration("web.yaml", "k8s:default/Service/web", "k8s_service", "")
        };
        let changed = changed(&[], &[service]);
        assert_eq!(changed.mentioned.names, names(&["web"]));
    }

    /// Issue #297: the Rust files that other crates compile are bound again, and
    /// those naming what they declare.
    #[test]
    fn files_of_other_crates_than_before_are_bound_again() {
        let roots = |files: &[(&str, &str)]| -> RootsOfFiles {
            let files = files.iter().map(|(file, roots)| {
                let roots = roots.split_whitespace().map(str::to_string);
                (file.to_string(), roots.collect())
            });
            files.collect()
        };
        let before = roots(&[
            ("src/cli.rs", "src/main.rs"),
            ("src/util.rs", "src/main.rs"),
            ("src/gone.rs", ""),
        ]);
        let after = roots(&[
            ("src/cli.rs", "src/main.rs"),
            ("src/util.rs", "src/lib.rs src/main.rs"),
        ]);
        let parsed = parse_repo(&[
            ("src/cli.rs", "pub fn start() {}\n"),
            ("src/util.rs", "pub fn warm() {}\n"),
        ]);
        let parsed: Vec<ResolutionEntity> = parsed.iter().map(ResolutionEntity::from).collect();
        let mut changed = ChangedDeclarations::default();
        changed.add_compiled_otherwise(&before, &before, &parsed);
        assert!(changed.is_empty());
        changed.add_compiled_otherwise(&before, &after, &parsed);
        assert!(mentions(&changed, "src/util.rs", "fn none() {}"));
        assert!(mentions(&changed, "src/gone.rs", "fn none() {}"));
        assert!(!mentions(&changed, "src/cli.rs", "fn none() {}"));
        assert!(mentions(
            &changed,
            "src/store.rs",
            "fn run() { util::warm(); }"
        ));
        assert!(!mentions(
            &changed,
            "src/store.rs",
            "fn run() { cli::start(); }"
        ));
    }

    /// Issue #242: a method of the object a function returns, and a function
    /// declared in another, are of that function.
    #[test]
    fn a_method_moved_to_another_function_changed() {
        let declared = |makes_a: &str, makes_b: &str| {
            let source = format!(
                "export function makeA() {{ return {{ {makes_a}() {{}} }}; }}\n\
                 export function makeB() {{\n  function {makes_b}() {{}}\n  \
                 return {{ {makes_b} }};\n}}\n"
            );
            let parsed = parse_repo(&[("make.ts", &source)]);
            let placed = parsed.iter().map(ResolutionEntity::from);
            with_owners(placed.map(|entity| Placed::from(&entity)).collect())
        };
        let owners = |declared: &BTreeSet<Declaration>| -> Vec<(String, String)> {
            let inner = declared.iter().filter(|d| !d.owner.is_empty());
            inner.map(|d| (d.name.clone(), d.owner.clone())).collect()
        };
        let before = declared("open", "close");
        let owned = |name: &str, owner: &str| (name.to_string(), owner.to_string());
        assert_eq!(
            owners(&before),
            [owned("close", "makeB"), owned("open", "makeA")]
        );
        let changed = ChangedDeclarations::between(&before, &declared("close", "open"));
        let expected = names(&["close", "open"]);
        assert_eq!(changed.mentioned.names, expected);
    }

    /// Issue #253: a method written in the object of a prototype is of its
    /// function, wherever that object is, and one of an object in it is not.
    #[test]
    fn a_method_moved_to_another_prototype_changed() {
        let declared = |head: &str, of_a: &str, of_b: &str| {
            let source = format!(
                "{head}export function A() {{}}\nA.prototype = {{\n  {of_a}() {{}},\n}};\n\
                 export function B() {{}}\nB.prototype = {{\n  {of_b}() {{}},\n}};\n"
            );
            let parsed = parse_repo(&[("kinds.js", &source)]);
            let placed = parsed.iter().map(ResolutionEntity::from);
            with_owners(placed.map(|entity| Placed::from(&entity)).collect())
        };
        let before = declared("", "open", "close");
        let moved_down = declared("\n// Two kinds.\n", "open", "close");
        assert!(ChangedDeclarations::between(&before, &moved_down).is_empty());
        let changed = ChangedDeclarations::between(&before, &declared("", "close", "open"));
        assert_eq!(changed.mentioned.names, names(&["A", "B", "close", "open"]));
        let nested = declared("", "doors: { shut() {} }, open", "close");
        let direct = declared("", "shut() {}, open", "close");
        let changed = ChangedDeclarations::between(&nested, &direct);
        assert_eq!(changed.mentioned.names, names(&["A", "shut"]));
    }

    /// Issue #253: what hides an inherited method, or is no method of the
    /// functions around it, may change without any declaration doing so.
    #[test]
    fn a_prototype_given_another_object_changed() {
        let changed_by = |before: &str, after: &str| {
            let declared = |source: &str| {
                let source = format!("export function A() {{}}\n{source}");
                let parsed = parse_repo(&[("kinds.js", &source)]);
                let placed = parsed.iter().map(ResolutionEntity::from);
                with_owners(placed.map(|entity| Placed::from(&entity)).collect())
            };
            ChangedDeclarations::between(&declared(before), &declared(after))
        };
        let given = |members: &str| format!("Object.assign(A.prototype, {{\n{members}\n}});");
        // `open: function () {}` is no entity in the arguments of a call.
        let without = given("shut() {},");
        let with = given("shut() {},\nopen: function () {},");
        assert_eq!(changed_by(&without, &with).mentioned.names, names(&["A"]));
        let moved_down = given("\n\nshut() {},");
        assert!(changed_by(&without, &moved_down).is_empty());
        let unnamed = "use({ doors: { shut() {} } });";
        let nested = given("doors: { shut() {} }, open() {}");
        let changed = changed_by(unnamed, &nested);
        assert_eq!(changed.mentioned.names, names(&["A", "open", "shut"]));
    }

    /// Two methods with one identity are told apart by their place alone.
    #[test]
    fn objects_that_changed_places_changed() {
        let declared = |source: &str| {
            let parsed = parse_repo(&[("tools.js", source)]);
            let placed = parsed.iter().map(ResolutionEntity::from);
            with_owners(placed.map(|entity| Placed::from(&entity)).collect())
        };
        let pump = "const pump = {\n  open() {},\n};\n";
        let valve = "const valve = {\n  open() {},\n};\n";
        let before = declared(&format!("{pump}{valve}"));
        let moved_down = declared(&format!("// Two tools.\n\n\n\n{pump}{valve}"));
        assert!(ChangedDeclarations::between(&before, &moved_down).is_empty());
        let swapped = declared(&format!("{valve}{pump}"));
        let changed = ChangedDeclarations::between(&before, &swapped);
        assert_eq!(changed.mentioned.names, names(&["open"]));
        // Those of one line are one entity of the graph.
        let places = declared("const a = { b: { c() {} }, d: { c() {} } };\nconst e = { c() {} };");
        let places = places.iter().filter(|declared| declared.name == "c");
        let places: BTreeSet<usize> = places.map(|declared| declared.place).collect();
        assert_eq!(places, BTreeSet::from([0, 1]));
    }

    /// Issue #235: a member of another type changes the calls of the files
    /// reading it, and what others give from it.
    #[test]
    fn a_name_of_another_type_changed() {
        let told = |source: &str| -> Vec<ResolutionEntity> {
            let parsed = parse_repo(&[("types.ts", source)]);
            parsed.iter().map(ResolutionEntity::from).collect()
        };
        let source = |imported: &str, log: &str, made: &str| {
            format!(
                "import {{ Logger, Clock }} from '{imported}';\n\
                 export class Page {{ private log: {log}; other: Clock; }}\n\
                 export function make() {{ return {made}(); }}\n"
            )
        };
        let before = told(&source("./a", "Logger", "open"));
        for (after, expected) in [
            (source("./a", "Logger", "open"), &[][..]),
            (source("./a", "Clock", "open"), &["log"]),
            (source("./b", "Logger", "open"), &["log", "other"]),
            (source("./a", "Logger", "close"), &["make"]),
        ] {
            let mut changed = ChangedDeclarations::default();
            let after = told(&after);
            let types = |entities: &[ResolutionEntity]| -> Vec<ToldTypes> {
                entities.iter().filter_map(ToldTypes::of).collect()
            };
            changed.add_told_types(&types(&before), &types(&after));
            assert_eq!(changed.mentioned.names, names(expected));
        }
        let mut rebased = Mentioned {
            names: names(&["open"]),
            ..Mentioned::default()
        };
        let given = given_from(before.iter(), &Packages::default(), &mut rebased);
        assert_eq!(given.names, names(&["make"]));
    }

    #[test]
    fn a_file_mentions_a_name_as_a_whole_word() {
        let css = declaration("a.css", "btn-primary", "css_class", "");
        let destructor = declaration("p.cpp", "~Pump", "cpp_method", "()");
        let function = declaration("a.py", "run", "python_function", "()");
        let select = declaration("page.ts", "$$", "method", "(selector)");
        let changed = changed(&[], &[css, destructor, function, select]);
        for (text, expected) in [
            ("run()", true),
            ("obj.run (1)", true),
            ("el.classList.add('btn-primary')", true),
            ("delete Pump;", true),
            ("val x = \"$run/items\"", true),
            ("await page.$$('a')", true),
            // Another spelling of the name in Rust (issue #302).
            ("r#run()", true),
            ("runner.rerun(run_all)", false),
            ("", false),
        ] {
            assert_eq!(mentions(&changed, "app.py", text), expected, "{text}");
        }
    }

    /// Issue #244: a message holds every word of its selector, and a property is
    /// read and given a value by other names.
    #[test]
    fn a_file_mentions_what_objective_c_declares() {
        let mut method = declaration("M.h", "M::go", "objc_method", "- (void)go:(int)a");
        method.name = "go:toPlace:".to_string();
        let property = declaration("M.h", "speed", "objc_property", "@property int speed");
        let mut category = declaration("M+E.h", "Pump(Extra)", "objc_category", "");
        category.fqn = "Pump".to_string();
        for (changed_one, text, expected) in [
            (&method, "[m go:1 toPlace:2];", true),
            (&method, "[m go:1];", false),
            (&property, "[m setSpeed:2];", true),
            (&property, "_speed = 1;", true),
            (&property, "m.speed", true),
            (&property, "m.speedy", false),
            (&category, "Pump *p;", true),
            (&category, "Extra", false),
        ] {
            let changed = changed(&[], std::slice::from_ref(changed_one));
            assert_eq!(mentions(&changed, "a.m", text), expected, "{text}");
        }
    }

    /// Issue #203: a VCL file is included by its name, under any directory,
    /// with a `vcl` version line or not.
    #[test]
    fn a_vcl_file_is_mentioned_by_its_file_name() {
        let file = "configurations/etc/varnish/extra.vcl";
        let vcl = |name: &str, fqn_path: &str| Declaration {
            name: name.to_string(),
            ..declaration(file, &format!("vcl:repo:{fqn_path}"), VCL_FILE_KIND, "")
        };
        let include = "include \"/etc/varnish/extra.vcl\";";
        for name in [file, "vcl 4.1"] {
            let changed = changed(&[], &[vcl(name, file)]);
            assert!(mentions(&changed, "default.vcl", include), "{name}");
            assert!(!mentions(
                &changed,
                "default.vcl",
                "vcl 4.1; sub configurations {}"
            ));
        }
        let line = vcl("/etc/varnish/other.vcl", "/etc/varnish/other.vcl");
        assert!(changed(&[], &[line]).is_empty());
    }

    /// Issue #200: the source files another one includes are compiled with it,
    /// and call each other's `static` functions: with one more or less, they
    /// are all bound again, whatever they mention.
    #[test]
    fn the_files_compiled_together_are_bound_again() {
        let unity = |sources: &[&str]| Declaration {
            included_sources: sources.iter().map(|source| source.to_string()).collect(),
            ..declaration("all.c", "<module>", "function", "")
        };
        let before = [unity(&["rt.c"])];
        assert!(changed(&before, &before).is_empty());
        let changed = changed(&before, &[unity(&["rt.c", "dl.c"])]);
        for (file, expected) in [("src/rt.c", true), ("dl.c", true), ("src/other.c", false)] {
            assert_eq!(mentions(&changed, file, "int x;"), expected, "{file}");
        }
    }

    /// Issue #289: a project of C# added or removed divides the files among
    /// others than before, whatever they mention; one edited does not.
    #[test]
    fn the_projects_of_csharp_bind_its_files_again() {
        let project = |file: &str, version: &str| {
            declaration(file, "Qa", "project_identity", &format!("nuget::{version}"))
        };
        let run = |before: &[Declaration], after: &[(&str, &str)], after_unfinished_run| {
            let files: Vec<(&str, &str)> = after.to_vec();
            let reindexed = parse_repo(&files);
            let reindexed: Vec<_> = reindexed.iter().map(ResolutionEntity::from).collect();
            let before = DeclaredBefore {
                rust_roots: None,
                declarations: before.iter().cloned().collect(),
                supertypes: Supertypes::new(),
                told_types: Vec::new(),
                after_unfinished_run,
            };
            before.has_other_csharp_projects(&reindexed)
        };
        let csproj = "<Project Sdk=\"Microsoft.NET.Sdk\"></Project>";
        let app = [("src/App/App.csproj", csproj)];
        let page = [("src/App/Page.cs", "class Page { }")];
        let of_app = [project("src/App/App.csproj", "1.0")];
        assert!(run(&[], &app, false));
        assert!(run(&of_app, &[], false));
        assert!(run(&of_app, &page, false));
        assert!(!run(&of_app, &app, false));
        assert!(!run(&[], &page, false));
        // What the run before this one did is not known.
        assert!(run(&of_app, &app, true));
        assert!(!run(&[], &page, true));

        let changed = ChangedDeclarations {
            csharp_projects: true,
            ..ChangedDeclarations::default()
        };
        assert!(!changed.is_empty());
        for (file, expected) in [("src/App/Page.cs", true), ("src/App/Page.kt", false)] {
            assert_eq!(mentions(&changed, file, "class Page"), expected, "{file}");
        }
    }

    /// `import f from "./a"` binds to the default export of `a`, whatever its
    /// name: the importers of a module that changed it are bound again.
    #[test]
    fn a_module_is_mentioned_by_its_importers() {
        let module = |file: &str, default_export: &str| Declaration {
            default_export: default_export.to_string(),
            ..declaration(file, "<module>", "function", "")
        };
        let direct = changed(&[module("src/a.js", "one")], &[module("src/a.js", "two")]);
        let index = changed(&[], &[module("src/lib/index.ts", "one")]);
        for (importer, text, of_direct, of_index) in [
            ("app.js", "import f from './a.js';", true, false),
            ("app.ts", "import f from \"../src/a\";", true, false),
            ("app.js", "const f = require('./lib');", false, true),
            ("app.js", "import f from './lib/index.js';", false, true),
            ("src/lib/open.ts", "import f from '.';", false, true),
            ("src/lib/open.ts", "import f from './index';", false, true),
            ("src/b.ts", "import f from '.';", false, false),
            // An alias, or a path from a source root.
            ("app.js", "import f from '@/a';", true, false),
            ("app.js", "import f from 'a';", true, false),
            ("app.js", "import f from 'b';", false, false),
            ("app.rb", "x = './a.js'", false, false),
        ] {
            assert_eq!(mentions(&direct, importer, text), of_direct, "{text}");
            assert_eq!(mentions(&index, importer, text), of_index, "{text}");
        }
        assert!(changed(&[module("a.js", "one")], &[module("a.js", "one")]).is_empty());
    }

    /// The importers of a module are those of a name it takes from another
    /// one, and of the function it exports by default, whatever they name it.
    #[test]
    fn what_a_module_exports_is_compared() {
        let first = |file: &str, given: &[&str]| Declaration {
            given_names: given.iter().map(|given| given.to_string()).collect(),
            ..declaration(file, "<module>", "function", "")
        };
        for (file, before, after, expected, modules) in [
            (
                "app/cg.py",
                vec!["add=.gen.add"],
                vec![],
                &["add"][..],
                &[][..],
            ),
            ("app/cg.py", vec!["*=.gen"], vec!["*=.db"], &[], &["cg"]),
            ("app/__init__.py", vec![], vec!["*=.gen"], &[], &["app"]),
            ("src/lib/index.ts", vec![], vec!["*=./db"], &[], &["lib"]),
            ("src/a.js", vec!["default=./db"], vec![], &[], &["a"]),
            // The methods of the first part hide those of the second one.
            (
                "src/a.js",
                vec!["A.*=pump", "A.*=valve"],
                vec!["A.*=valve", "A.*=pump"],
                &["A"],
                &[],
            ),
        ] {
            let changed = changed(&[first(file, &before)], &[first(file, &after)]);
            assert_eq!(changed.mentioned.names, names(expected), "{file}");
            assert_eq!(changed.mentioned.modules, names(modules), "{file}");
            assert_eq!(changed.rebased, changed.mentioned, "{file}");
        }
        let module = Declaration {
            default_export: "open".to_string(),
            ..declaration("src/db.ts", "<module>", "function", "")
        };
        let open = |signature: &str| declaration("src/db.ts", "open", "function", signature);
        let edited = changed(&[module.clone(), open("(a)")], &[module, open("(a, b)")]);
        assert_eq!(edited.mentioned.modules, names(&["db"]));
        // `export default () => {}` has no name for others to mention.
        let unnamed = |signature: &str| declaration("src/db.ts", "default", "function", signature);
        let edited = changed(&[unnamed("(a)")], &[unnamed("(a, b)")]);
        assert_eq!(edited.mentioned.modules, names(&["db"]));
        assert!(edited.mentioned.names.is_empty());
        // A file is a module once it declares something.
        let added = changed(
            &[],
            &[declaration("src/db.py", "open", "python_function", "()")],
        );
        assert_eq!(added.mentioned.modules, names(&["db"]));
        assert!(mentions(&added, "app.py", "import src.db as store"));
        assert!(!mentions(&added, "app.java", "import src.db;"));
        let package = changed(&[first("src/app/__init__.py", &["*=.gen"])], &[]);
        for (file, text, expected) in [
            ("src/app/api/users.py", "from .. import add", true),
            ("src/app/api/users.py", "from json import loads", false),
            ("src/web/users.py", "from . import add", false),
        ] {
            assert_eq!(mentions(&package, file, text), expected, "{file} {text}");
        }
    }

    /// A specifier starting with the name of a package names another module
    /// once a manifest declares or depends on it. Its version tells nothing.
    #[test]
    fn a_package_is_mentioned_by_its_name() {
        let entity = |fqn: &str, kind: &str| Declaration {
            name: fqn.to_string(),
            ..declaration("web/package.json", fqn, kind, "")
        };
        let identity = entity("npm:@qa/web", "project_identity");
        let old = entity("npm:lodash:^4.0.0", "build_dependency");
        let new = entity("npm:lodash:^5.0.0", "build_dependency");
        let declared = changed(&[], &[identity.clone(), old.clone()]);
        for (text, expected) in [
            ("import { open } from '@qa/web/db';", true),
            ("import map from 'lodash/map';", true),
            ("import { open } from './web';", false),
        ] {
            assert_eq!(mentions(&declared, "src/app.ts", text), expected, "{text}");
        }
        assert!(changed(&[identity.clone(), old], &[identity, new]).is_empty());
    }

    /// A function others call by another name, or through a module exporting
    /// all of another one, changes for them too.
    #[test]
    fn the_names_a_module_takes_from_another_are_followed() {
        let gives = |file: &str, given: &[&str]| ResolutionEntity {
            given_names: given.iter().map(|given| given.to_string()).collect(),
            file_path: file.to_string(),
            ..parsed("<module>", &[])
        };
        let alias = |file: &str, name: &str, module: &str, original: &str| ResolutionEntity {
            alias_module_path: Some(module.to_string()),
            original_export_name: Some(original.to_string()),
            file_path: file.to_string(),
            ..parsed(name, &[])
        };
        let default = |file: &str, name: &str| ResolutionEntity {
            default_export: Some(name.to_string()),
            file_path: file.to_string(),
            ..parsed("<module>", &[])
        };
        let entities = [
            gives("app/cg.py", &["assist=app.gen.helper", "views=.api.views"]),
            gives(
                "web/api.ts",
                &["api.stop()=halt", "form().find()=./users#findUser"],
            ),
            gives("app/facade.py", &["plus=app.cg.assist"]),
            gives(
                "web/kids.js",
                &[
                    "Child.*=./valve#Valve",
                    "Child.*={3-9}",
                    "Kid.*=<Phaser.Sprite>",
                ],
            ),
            gives("app/stars.py", &["*=.gen"]),
            gives("app/__init__.py", &["*=.stars"]),
            gives("web/pkg/src/index.ts", &["*=./store"]),
            gives("web/whole.js", &["*=@qa/web", "default=@qa/web"]),
            gives("log/lib/logger.js", &["*=./write"]),
            alias("web/more.ts", "run", "../web/whole", "default"),
            alias("web/other.ts", "open", "./db", "connect"),
            alias("web/other.ts", "db", "./db", "*"),
            alias("web/last.ts", "default", "./other", "open"),
            default("web/main.ts", "open"),
        ];
        let package = |name: &str, manifest: &str, given: &[&str]| {
            let given: Vec<String> = given.iter().map(|given| given.to_string()).collect();
            NpmPackage::of(name, manifest, &given).expect("an npm package")
        };
        let packages = Packages(vec![
            package("npm:@qa/web", "web/pkg/package.json", &[]),
            package(
                "npm:@qa/log",
                "log/package.json",
                &["entry=lib/logger.js", "entry/use/*=lib/log*.js"],
            ),
        ]);
        let known = |names_known: &[&str], modules: &[&str]| Mentioned {
            names: names(names_known),
            modules: names(modules),
            ..Mentioned::default()
        };
        for (changed, expected) in [
            (known(&["helper"], &[]), known(&["assist", "plus"], &[])),
            (known(&[], &["views"]), known(&["views"], &[])),
            (
                known(&[], &["gen"]),
                known(&["assist", "plus"], &["stars", "app"]),
            ),
            (
                known(&[], &["store"]),
                known(&["run"], &["src", "web", "whole"]),
            ),
            (
                known(&[], &["write"]),
                known(&[], &["log", "logger", "ger"]),
            ),
            (
                known(&["connect"], &[]),
                known(&["open"], &["last", "main"]),
            ),
            (
                known(&[], &["db"]),
                known(&["db", "open"], &["last", "main"]),
            ),
            (known(&["halt"], &[]), known(&["stop"], &[])),
            (known(&["findUser"], &[]), known(&["find"], &[])),
            (known(&[], &["users"]), known(&["find"], &[])),
            (known(&["Valve"], &[]), known(&["Child"], &[])),
            (known(&[], &["valve"]), known(&["Child"], &[])),
            (known(&["Sprite"], &[]), known(&["Kid"], &[])),
            (known(&["unknown"], &["none"]), known(&[], &[])),
        ] {
            let mut rebased = changed.clone();
            let mut given = given_from(entities.iter(), &packages, &mut rebased);
            // Those named after them are told apart.
            given.values.clear();
            assert_eq!(given, expected, "{changed:?}");
        }
    }

    /// A Python class is called by its name, its constructor never named.
    #[test]
    fn a_python_constructor_changes_its_class() {
        let init = declaration("m.py", "Outer.Worker.__init__", "python_method", "(self)");
        let changed = changed(&[], &[init]);
        assert!(changed.rebased.names.contains("Worker"));
        assert!(mentions(&changed, "app.py", "w = Outer.Worker()"));
    }

    fn parsed(fqn: &str, supertypes: &[&str]) -> ResolutionEntity {
        let name = fqn.rsplit('.').next().unwrap_or(fqn);
        let mut entity = ParsedEntity::new(
            name,
            crate::models::EntityKind::PythonClass,
            fqn,
            None,
            None,
            "python",
            "app.py",
            1,
            2,
            None,
            "repo",
        );
        entity.reference_intents = supertypes
            .iter()
            .map(|parent| ReferenceIntent::Extends {
                parent: parent.to_string(),
                line: 1,
            })
            .collect();
        ResolutionEntity::from(&entity)
    }

    /// The supertypes that the types of `app.py` are linked to, each by its name
    /// and its file.
    fn linked(types: &[(&str, &str, &str)]) -> Supertypes {
        let types = types.iter().map(|(fqn, supertype, file)| {
            let supertype = Supertype {
                name: supertype.to_string(),
                fqn: supertype.to_string(),
                file_path: file.to_string(),
                repo_name: "repo".to_string(),
            };
            let key = ("app.py".to_string(), fqn.to_string());
            (key, BTreeSet::from([supertype]))
        });
        types.collect()
    }

    /// A type given other supertypes changes what its subtypes inherit; one
    /// written as before does not, a supertype no file declares being only a
    /// name to look up.
    #[test]
    fn supertypes_are_compared_with_the_linked_ones() {
        let stored = linked(&[
            ("Same", "Base", "a.py"),
            ("Moved", "Old", "a.py"),
            ("Dropped", "Base", "a.py"),
        ]);
        let reindexed = [
            parsed("Same", &["models.Base"]),
            parsed("Moved", &["New"]),
            parsed("Dropped", &[]),
            parsed("External", &["Exception"]),
            parsed("Plain", &[]),
        ];
        let edit = |fqn: &str, removed: bool, added: &[&str]| {
            let added = added.iter().map(|name| name.to_string()).collect();
            let edited = ("app.py".to_string(), fqn.to_string());
            (edited, SupertypeEdit { removed, added })
        };
        assert_eq!(
            supertype_edits(&stored, &reindexed),
            BTreeMap::from([
                edit("Moved", true, &["New"]),
                edit("Dropped", true, &[]),
                edit("External", false, &["Exception"]),
            ])
        );
        let mut changed = ChangedDeclarations::default();
        changed.rebase("Moved");
        assert!(mentions(&changed, "a.py", "class A(Moved): pass"));
    }

    /// One written as before is another type when it is linked elsewhere, or no
    /// longer. What the run told already is left out.
    #[test]
    fn a_supertype_linked_elsewhere_is_another_one() {
        let before = linked(&[("Same", "Base", "a.py"), ("Moved", "Old", "a.py")]);
        let reindexed = [parsed("Same", &["Base"]), parsed("Moved", &["New"])];
        let none = Mentioned::default();
        let known = Mentioned {
            values: BTreeSet::from([(LanguageFamily::Python, "Same".to_string())]),
            ..Mentioned::default()
        };
        let moved = ("Moved", "New", "a.py");
        for (after, rebased, expected) in [
            (linked(&[("Same", "Base", "a.py"), moved]), &none, &[][..]),
            (linked(&[("Same", "Base", "b.py"), moved]), &none, &["Same"]),
            (linked(&[moved]), &none, &["Same"]),
            (linked(&[("Same", "Base", "b.py"), moved]), &known, &[]),
        ] {
            let changed = ChangedDeclarations::to_homonyms(&before, &after, &reindexed, rebased);
            assert_eq!(changed.rebased.names, names(expected), "{after:?}");
        }
    }

    /// Issue #313: a value of no written type is one of the class it is named
    /// after, in the languages that can use that class.
    #[test]
    fn a_type_changes_the_values_named_after_it() {
        for (of_type, kind, file, text, expected) in [
            ("a.ts", "class", "b.js", "bigDisk.fetch()", true),
            ("a.ts", "class", "b.ts", "this._big_disk.fetch()", true),
            ("a.ts", "class", "b.ts", "bigDisks.fetch()", false),
            ("a.ts", "class", "b.py", "big_disk.fetch()", false),
            ("a.ts", "function", "b.ts", "bigDisk.fetch()", false),
            ("a.py", "python_class", "b.py", "big_disk.fetch()", true),
            ("q/A.java", "interface", "q/b.kt", "bigDisk.fetch()", true),
            ("a.cs", "csharp_class", "b.cs", "_bigDisk.Fetch()", true),
            ("a.hpp", "cpp_class", "b.cpp", "m_bigDisk->fetch()", true),
            ("a.hpp", "cpp_class", "b.mm", "[mainBigDisk fetch]", true),
            ("a.cs", "csharp_class", "b.cs", "mainBigDisk.Fetch()", false),
            ("a.rs", "rust_struct", "b.rs", "big_disk.fetch()", false),
        ] {
            let declared = declaration(of_type, "BigDisk", kind, "");
            let declared = std::slice::from_ref(&declared);
            for changed in [changed(&[], declared), changed(declared, &[])] {
                assert_eq!(mentions(&changed, file, text), expected, "{file}: {text}");
            }
        }
    }

    /// A supertype is followed under the name its own file gives it, and through
    /// the module it is taken from.
    #[test]
    fn a_supertype_imported_under_another_name_is_followed() {
        let scope = |scope: ImportScope| Some(std::sync::Arc::new(scope));
        let pair = |a: &str, b: &str| vec![(a.to_string(), b.to_string())];
        let base = parsed("X", &["B"]);
        let javascript = |original: &str| ImportScope {
            module_sources: pair("B", "./lib/base"),
            imported_names: pair("B", original),
            ..ImportScope::default()
        };
        for (file, imports, names_of_it, modules) in [
            (
                "a.ts",
                javascript("Base"),
                &["B", "Base"][..],
                &["base"][..],
            ),
            ("a.ts", javascript("default"), &["B"], &["base"]),
            (
                "a.kt",
                ImportScope {
                    imports: pair("B", "com.qa.Base"),
                    ..ImportScope::default()
                },
                &["B", "Base"],
                &[],
            ),
            (
                "a.py",
                ImportScope {
                    module_sources: pair("B", ".models.Base"),
                    ..ImportScope::default()
                },
                &["B", "Base"],
                &["Base", "models"],
            ),
        ] {
            let class = ResolutionEntity {
                file_path: file.to_string(),
                import_scope: scope(imports),
                ..base.clone()
            };
            let expected = Mentioned {
                names: names(names_of_it),
                modules: names(modules),
                ..Mentioned::default()
            };
            assert_eq!(supertypes_of(&class), expected, "{file}");
        }
    }

    /// Issue #198: a Rust type inherits nothing a call binds through, and the
    /// `impl` blocks linking it to its traits may be in any file: editing the
    /// type's file binds no other one again, and binding that file again
    /// deletes none of these edges.
    #[test]
    fn the_traits_of_a_rust_type_are_not_its_own() {
        let mut disk = ResolutionEntity {
            uuid: Uuid::from_u128(1),
            file_path: "src/disk.rs".to_string(),
            ..parsed("Disk", &["Display"])
        };
        assert!(supertype_edits(&Supertypes::new(), std::slice::from_ref(&disk)).is_empty());
        let edge = |rel_type: &str, target: u128| StoredEdge {
            source: disk.uuid,
            rel_type: rel_type.to_string(),
            target: Uuid::from_u128(target),
        };
        let stored = HashSet::from([edge("IMPLEMENTS", 2), edge("REFERENCES", 2)]);
        let references = edge("REFERENCES", 2);
        assert_eq!(
            keep_unstored(std::slice::from_mut(&mut disk), stored),
            [references]
        );
    }

    /// What a type inherits changes for every type below it, whatever the
    /// order they are read in.
    #[test]
    fn subtypes_are_followed_by_the_names_they_extend() {
        let entities = [
            parsed("app.Last", &["Middle"]),
            parsed("app.Middle", &["lib.Base<String>"]),
            parsed("app.Aside", &["Other"]),
            parsed("app.Base", &[]),
        ];
        let mut rebased = Mentioned {
            names: names(&["Base"]),
            ..Mentioned::default()
        };
        let packages = Packages::default();
        let below = given_from(entities.iter(), &packages, &mut rebased);
        assert_eq!(below.names, names(&["Last", "Middle"]));
        assert!(given_from(entities.iter(), &packages, &mut rebased).is_empty());

        let class = declaration("lib/Base.java", "lib.Base", "class", "");
        let removed = changed(&[class], &[]);
        assert_eq!(removed.rebased.names, names(&["Base"]));
    }

    /// Only what differs is written: an edge the graph holds is not created
    /// again, and one no reference makes any more is deleted, whatever its
    /// target is named (`pet.getName()` once `Pet` is gone). Edges not bound
    /// by name stay.
    #[test]
    fn only_the_edges_that_differ_are_written() {
        let uuid = Uuid::from_u128;
        let edge = |rel_type: &str, target: u128| StoredEdge {
            source: uuid(1),
            rel_type: rel_type.to_string(),
            target: uuid(target),
        };
        let calls = |targets: &[u128]| -> Vec<(Uuid, RelationshipType)> {
            targets
                .iter()
                .map(|target| (uuid(*target), RelationshipType::Calls))
                .collect()
        };
        let mut entities = [ResolutionEntity {
            uuid: uuid(1),
            relationships: [calls(&[2, 3]), vec![(uuid(6), RelationshipType::RoutesTo)]].concat(),
            ..parsed("Main", &[])
        }];
        let stored = HashSet::from([
            edge("CALLS", 2),
            edge("CONTAINS", 9),
            edge("ROUTES_TO", 6),
            edge("CALLS", 10),
        ]);

        let deleted = keep_unstored(&mut entities, stored);
        assert_eq!(deleted, [edge("CALLS", 10)]);
        assert_eq!(entities[0].relationships, calls(&[3]));
    }

    /// Issue #212: an edited `#include` binds again every file compiled with
    /// those it names, whatever the depth.
    #[test]
    fn an_include_binds_again_what_is_compiled_together() {
        let mid = Declaration {
            included_sources: vec!["leaf.c".to_string()],
            ..declaration("src/mid.c", "mid_run", "c_function", "(void)")
        };
        let without = Declaration {
            included_sources: Vec::new(),
            ..mid.clone()
        };
        let mut changed = changed(&[mid], &[without]);
        let includes = |file: &str, sources: &[&str]| {
            let sources = sources.iter().map(|source| source.to_string()).collect();
            (file.to_string(), sources)
        };
        changed.follow_included(&[
            includes("src/top.c", &["unity.c"]),
            includes("src/unity.c", &["mid.c", "other.c"]),
            includes("src/apart.c", &["alone.c"]),
        ]);
        let compiled: Vec<&str> = changed.compiled.iter().map(String::as_str).collect();
        assert_eq!(compiled, ["leaf.c", "mid.c", "other.c", "top.c", "unity.c"]);
    }

    /// Issues #205, #206 and #219: what a Rust file says for the calls of
    /// others changed the names those mention.
    #[test]
    fn a_changed_rust_fact_changes_the_names_it_tells() {
        for (fact, expected) in [
            ("c_add", vec!["c_add"]),
            ("c rs_sym=qa::rs_add", vec!["rs_add", "rs_sym"]),
            ("=qa::Store for qa::Disk", vec!["Disk", "Store"]),
            (
                "qa::ext::Vec::cry=ext::*::Shout|qa::?::Shout for qa::?::Vec",
                vec!["Shout", "Shout", "Vec", "cry"],
            ),
            // Any type is not a name every file mentions.
            ("=qa::Store for *", vec!["Store"]),
            ("qa::Disk::&=*", vec!["Disk"]),
            ("qa::Disk::&=qa::store::Tape", vec!["Disk", "Tape"]),
        ] {
            let mut names = names_of_fact(fact);
            names.sort();
            assert_eq!(names, expected, "{fact}");
        }
        let changed = changed(&[saying(&["c_add", "c_sub"])], &[saying(&["c_add"])]);
        assert!(changed.mentioned.names.contains("c_sub"));
        assert!(!changed.mentioned.names.contains("c_add"));
    }

    /// Issue #308: a call may tell the type of a value by its name alone, so a
    /// trait that the type gains or loses changes the values named after it. A
    /// method of an `impl` block does not: it is mentioned by its own name.
    #[test]
    fn a_trait_changes_the_values_named_after_its_type() {
        let load = "=qa::Load for qa::PriceRules";
        let save = "=qa::Save for qa::PriceRules";
        let used = "qa::PriceRules::&=qa::Tape";
        let method = "qa::PriceRules::fetch=qa::Load for qa::PriceRules";
        for (before, after, expected) in [
            (&[][..], &[load][..], true),
            (&[load], &[], true),
            (&[load], &[save], true),
            (&[], &[used], true),
            (&[load], &[load, method], false),
            (&[load, method], &[load], false),
        ] {
            let changed = changed(&[saying(before)], &[saying(after)]);
            for (file, text, is_value) in [
                (
                    "src/b.rs",
                    "let price_rules = open(); price_rules.get();",
                    true,
                ),
                ("src/b.rs", "self._price_rules.get();", true),
                ("src/b.rs", "let rules = open(); rules.get();", false),
                ("b.py", "price_rules.get()", false),
            ] {
                let found = mentions(&changed, file, text);
                assert_eq!(
                    found,
                    expected && is_value,
                    "{before:?} -> {after:?}: {text}"
                );
            }
        }
    }

    /// What a Rust file declares is followed through the names others give it,
    /// and to the types whose values are used as its own.
    #[test]
    fn the_names_given_to_a_rust_declaration_are_followed() {
        let gives = |facts: &[&str]| ResolutionEntity {
            rust_file: crate::models::RustFileFacts {
                reexports: facts.iter().map(|fact| fact.to_string()).collect(),
                ..Default::default()
            },
            file_path: "src/lib.rs".to_string(),
            ..parsed("lib", &[])
        };
        let entities = [
            gives(&["qa::open=qa::a::load", "qa::prelude::*=qa::load"]),
            gives(&["qa::prelude::start=qa::open|qa::?::open"]),
            gives(&["qa::Reel::&=qa::Tape", "qa::same::load=qa::a::load"]),
        ];
        let load = declaration("src/a.rs", "qa::a::load", "rust_function", "()");
        let mut added = changed(&[], &[load]);
        let given =
            |rebased: &mut Mentioned| given_from(entities.iter(), &Packages::default(), rebased);
        assert_eq!(given(&mut added.rebased).names, names(&["open", "start"]));
        for (fact, values) in [
            ("qa::a::Tape::&=qa::Film", &["Reel"][..]),
            ("=qa::Store for qa::a::Tape", &["Reel"]),
            ("qa::a::Tape::load=qa::Store for qa::a::Tape", &[]),
        ] {
            let mut said = changed(&[saying(&[])], &[saying(&[fact])]);
            let given = given(&mut said.rebased);
            assert_eq!(given.names, names(&["Reel"]), "{fact}");
            let values = values
                .iter()
                .map(|it| (LanguageFamily::Rust, it.to_string()));
            assert_eq!(given.values, values.collect(), "{fact}");
        }
    }
}
