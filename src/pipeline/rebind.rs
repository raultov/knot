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
//! These files are parsed, never embedded nor written: their entities are the
//! ones the graph already holds, so only the edges that differ are created or
//! deleted. A run that edits function bodies changes no declaration and reads
//! no other file.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Result;
use rayon::prelude::*;
use tokio::sync::mpsc;
use tracing::info;
use uuid::Uuid;

use crate::cli_tools::kinds::{PROSE_KINDS, TYPE_KINDS};
use crate::db::graph::{Declaration, DeclarationExt, GraphDb, StoredEdge, Supertypes};
use crate::models::{ParsedEntity, ReferenceIntent, RelationshipType, ResolutionEntity};
use crate::pipeline::files::to_repo_relative;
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

/// Extensions of the files that import a module by its path.
const MODULE_EXTENSIONS: &[&str] = &["ts", "tsx", "cts", "js", "mjs", "cjs", "jsx"];

/// Kinds no reference is resolved to by name, documentation aside.
const UNREFERRED_KINDS: &[&str] = &["http_endpoint", "http_client_call", "project_identity"];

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

/// What the files an incremental run re-indexes or removes declared before it.
pub(crate) struct DeclaredBefore {
    declarations: BTreeSet<Declaration>,
    supertypes: Supertypes,
    /// Whether the previous run did not end: the graph may already hold what
    /// this one declares, without the edges into it.
    after_unfinished_run: bool,
}

impl DeclaredBefore {
    /// Read them, before the entities of `files` (repo-relative) are deleted.
    pub(crate) async fn read(
        graph_db: &GraphDb,
        repo_name: &str,
        files: &[String],
        after_unfinished_run: bool,
    ) -> Result<Self> {
        Ok(Self {
            declarations: graph_db.declarations_in_files(repo_name, files).await?,
            supertypes: graph_db.supertypes_in_files(repo_name, files).await?,
            after_unfinished_run,
        })
    }

    /// The entities of the `unchanged` files to bind again, `reindexed` being
    /// those the run indexed.
    pub(crate) async fn rebind(
        self,
        reindexed: &[ResolutionEntity],
        unchanged: UnchangedFiles<'_>,
        graph_db: &GraphDb,
    ) -> Result<Rebound> {
        let changed = self
            .changed_by(reindexed, &unchanged.parse_cfg.repo_name, graph_db)
            .await?;
        Rebound::read(changed, reindexed, &unchanged).await
    }

    /// What the run changed, `reindexed` being the entities it indexed: every
    /// one of them after an unfinished run.
    async fn changed_by(
        self,
        reindexed: &[ResolutionEntity],
        repo_name: &str,
        graph_db: &GraphDb,
    ) -> Result<ChangedDeclarations> {
        let after: BTreeSet<Declaration> = reindexed.iter().map(Declaration::from).collect();
        let before = if self.after_unfinished_run {
            self.declarations.difference(&after).cloned().collect()
        } else {
            self.declarations
        };
        let mut changed = ChangedDeclarations::between(&before, &after);
        let edits = supertype_edits(&self.supertypes, reindexed);
        // A supertype no file declares was not linked before either.
        let added: Vec<String> = edits
            .values()
            .flat_map(|edit| edit.added.iter().cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let declared: HashSet<String> = graph_db
            .declared_types(repo_name, &added)
            .await?
            .into_iter()
            .collect();
        for (name, edit) in edits {
            if edit.removed || edit.added.iter().any(|name| declared.contains(name)) {
                changed.rebase(&name);
            }
        }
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

/// The [`SupertypeEdit`] of each type of `reindexed`, by name, those with none
/// aside.
fn supertype_edits(
    stored: &Supertypes,
    reindexed: &[ResolutionEntity],
) -> BTreeMap<String, SupertypeEdit> {
    // Several entities may share an FQN: a type and its `impl` blocks.
    let mut written = Supertypes::new();
    let mut names: HashMap<(&str, &str), &str> = HashMap::new();
    for entity in reindexed {
        names.insert((&entity.file_path, &entity.fqn), &entity.name);
        written
            .entry((entity.file_path.clone(), entity.fqn.clone()))
            .or_default()
            .extend(supertype_names(entity));
    }
    let none = BTreeSet::new();
    let mut edits: BTreeMap<String, SupertypeEdit> = BTreeMap::new();
    for (key, written) in &written {
        let stored = stored.get(key).unwrap_or(&none);
        if stored != written
            && let Some(name) = names.get(&(key.0.as_str(), key.1.as_str()))
        {
            let edit = edits.entry(name.to_string()).or_default();
            edit.removed |= !stored.is_subset(written);
            edit.added.extend(written.difference(stored).cloned());
        }
    }
    edits
}

/// The simple names of the supertypes `entity` is written with.
fn supertype_names(entity: &ResolutionEntity) -> BTreeSet<String> {
    entity
        .reference_intents
        .iter()
        .filter_map(supertype_name)
        .collect()
}

/// The simple name of the supertype `intent` names, if it names one.
fn supertype_name(intent: &ReferenceIntent) -> Option<String> {
    let (ReferenceIntent::Extends { parent: name, .. }
    | ReferenceIntent::Implements {
        interface: name, ..
    }) = intent
    else {
        return None;
    };
    let name = name.split(['<', '[', '(']).next()?;
    name.rsplit(['.', ':']).next().map(str::to_string)
}

/// The names of the types of `entities` below those `rebased`, which they
/// join: a type names its supertypes, so a chain is followed without the
/// graph, where the edges into a removed type are gone and those into an
/// added one are yet to be created.
fn subtypes_of<'a>(
    entities: impl Iterator<Item = &'a ResolutionEntity>,
    rebased: &mut BTreeSet<String>,
) -> BTreeSet<String> {
    let mut types: Vec<(&str, BTreeSet<String>)> = entities
        .map(|entity| (entity.name.as_str(), supertype_names(entity)))
        .filter(|(_, supertypes)| !supertypes.is_empty())
        .collect();
    let mut subtypes = BTreeSet::new();
    loop {
        let (below, others): (Vec<_>, Vec<_>) = types
            .into_iter()
            .partition(|(_, supertypes)| !supertypes.is_disjoint(rebased));
        if below.is_empty() {
            return subtypes;
        }
        for (name, _) in below {
            if rebased.insert(name.to_string()) {
                subtypes.insert(name.to_string());
            }
        }
        types = others;
    }
}

/// The declarations a run changed, as the other files refer to them.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ChangedDeclarations {
    /// The names declared by an added, removed or modified declaration.
    names: BTreeSet<String>,
    /// The names of the types whose subtypes inherit something else: added,
    /// removed, with other supertypes, or a Python class with another
    /// constructor.
    rebased: BTreeSet<String>,
    /// The JavaScript and TypeScript modules added, removed or with another
    /// default export, by the last segment they are imported with.
    modules: BTreeSet<String>,
}

impl ChangedDeclarations {
    /// What differs between what the files of a run declared `before` it and
    /// `after` it.
    pub(crate) fn between(before: &BTreeSet<Declaration>, after: &BTreeSet<Declaration>) -> Self {
        let mut changed = Self::default();
        for declaration in before.symmetric_difference(after) {
            changed.add(declaration);
        }
        changed
    }

    fn add(&mut self, declaration: &Declaration) {
        let kind = declaration.kind.as_str();
        if declaration.name.is_empty()
            || UNREFERRED_KINDS.contains(&kind)
            || PROSE_KINDS.contains(&kind)
        {
            return;
        }
        if declaration.name.starts_with('<') {
            // `<module>`: what a file declares by its default export.
            self.modules
                .extend(module_segment(&declaration.file_path).map(str::to_string));
            return;
        }
        if declaration.name == PYTHON_CONSTRUCTOR
            && let Some((class, _)) = declaration.fqn.rsplit_once('.')
        {
            self.rebase(class.rsplit('.').next().unwrap_or(class));
        }
        if TYPE_KINDS.contains(&kind) {
            self.rebase(&declaration.name);
        }
        self.names.insert(declaration.name.clone());
    }

    /// Record that what the type `name` inherits changed: the files naming it
    /// are bound again, and those naming a subtype.
    fn rebase(&mut self, name: &str) {
        self.names.insert(name.to_string());
        self.rebased.insert(name.to_string());
    }

    fn is_empty(&self) -> bool {
        self.names.is_empty() && self.modules.is_empty()
    }
}

/// How the files referring to [`ChangedDeclarations`] are told from others.
struct Mentions<'a> {
    /// The longest identifier of each changed name: a name may hold other
    /// characters (`btn-primary`, `~Pump`).
    words: HashSet<&'a str>,
    /// The names holding no identifier (puppeteer's `$`).
    symbols: Vec<&'a str>,
    modules: &'a BTreeSet<String>,
}

impl<'a> Mentions<'a> {
    fn of(changed: &'a ChangedDeclarations) -> Self {
        let mut words = HashSet::new();
        let mut symbols = Vec::new();
        for name in &changed.names {
            match identifiers(name).max_by_key(|word| word.len()) {
                Some(word) => {
                    words.insert(word);
                }
                None => symbols.push(name.as_str()),
            }
        }
        Self {
            words,
            symbols,
            modules: &changed.modules,
        }
    }

    /// Whether `text`, the content of `path`, mentions a changed name or
    /// imports a changed module.
    fn found_in(&self, text: &str, path: &Path) -> bool {
        identifiers(text).any(|word| self.words.contains(word))
            || self.symbols.iter().any(|symbol| text.contains(symbol))
            || (!self.modules.is_empty()
                && has_extension(path, MODULE_EXTENSIONS)
                && module_specifiers(text)
                    .filter_map(module_segment)
                    .any(|segment| self.modules.contains(segment)))
    }
}

/// The identifiers of `text`, whatever its language: a `$` separates them,
/// since it starts a variable in a template (`"$BASE/items"`).
fn identifiers(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
}

/// The last segment of a module path, without its extension: what an import
/// names it by. A directory's `index` is imported by the directory too.
fn module_segment(path: &str) -> Option<&str> {
    let stem = |segment: &'_ str| segment.split('.').next().unwrap_or(segment).len();
    let mut segments = path.rsplit('/');
    let last = segments.next()?;
    let last = &last[..stem(last)];
    let segment = if last == "index" {
        segments.next().unwrap_or(last)
    } else {
        last
    };
    (!segment.is_empty()).then_some(segment)
}

/// The relative module specifiers quoted in `text` (`"./a.js"`, `'../lib'`).
fn module_specifiers(text: &str) -> impl Iterator<Item = &str> {
    ['"', '\'', '`'].into_iter().flat_map(move |quote| {
        text.split(quote)
            .filter(|quoted| quoted.starts_with('.') && !quoted.contains(['\n', ' ']))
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

/// The entities of unchanged files whose references a run binds again.
#[derive(Default)]
pub(crate) struct Rebound {
    pub(crate) entities: Vec<ResolutionEntity>,
    /// The names of the changed declarations.
    names: BTreeSet<String>,
}

impl Rebound {
    /// The entities of the unchanged files referring to what the run
    /// `changed`, `reindexed` being those it indexed.
    async fn read(
        mut changed: ChangedDeclarations,
        reindexed: &[ResolutionEntity],
        unchanged: &UnchangedFiles<'_>,
    ) -> Result<Self> {
        let names = changed.names.clone();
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
            let (files, rest) =
                tokio::task::spawn_blocking(move || files_mentioning(others, &changed)).await?;
            others = rest;
            read += files.len();
            if !files.is_empty() {
                entities.extend(parse_unchanged(files, unchanged).await?);
            }
            // The subtypes these files declare inherit something else too.
            changed = ChangedDeclarations {
                names: subtypes_of(reindexed.iter().chain(&entities), &mut rebased),
                ..ChangedDeclarations::default()
            };
        }
        if read > 0 {
            info!(
                "Binding again the references of {read} unchanged file(s) mentioning a changed declaration"
            );
        }
        Ok(Self { entities, names })
    }

    /// Once the references of `entities`, those of the unchanged files, are
    /// resolved: leave in their `relationships` only the edges the graph does
    /// not hold, and delete those it holds that they no longer make.
    pub(crate) async fn keep_new_edges(
        entities: &mut [ResolutionEntity],
        names: &BTreeSet<String>,
        graph_db: &GraphDb,
    ) -> Result<()> {
        let sources: Vec<Uuid> = entities.iter().map(|entity| entity.uuid).collect();
        let stored = graph_db.edges_from(&sources).await?;
        let unbound = keep_unstored(entities, stored);
        let created: Vec<Uuid> = entities
            .iter()
            .flat_map(|entity| entity.relationships.iter().map(|(target, _)| *target))
            .collect();
        let fqns = graph_db.fqns_of(&created).await?;
        let unbound = keep_among_homonyms(entities, unbound, &fqns, names);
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

    /// The entities, and the names of the changed declarations.
    pub(crate) fn into_parts(self) -> (Vec<ResolutionEntity>, BTreeSet<String>) {
        (self.entities, self.names)
    }
}

/// Drop from the `relationships` of `entities` those among `stored`, and
/// return the stored ones bound by name that they do not hold.
fn keep_unstored(
    entities: &mut [ResolutionEntity],
    stored: HashSet<StoredEdge>,
) -> Vec<StoredEdge> {
    let mut unbound: HashMap<(Uuid, String, Uuid), StoredEdge> = stored
        .into_iter()
        .map(|edge| ((edge.source, edge.rel_type.clone(), edge.target), edge))
        .collect();
    for entity in entities {
        let source = entity.uuid;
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
        .collect()
}

/// Entities sharing an FQN (a class and an interface of one name, a Python
/// class two modules declare) are one to a reference: which of them it binds
/// to depends on the order they were read in. An `unbound` edge replaced by
/// one to such a homonym is kept instead of it, unless what they are named
/// changed; the others are returned.
fn keep_among_homonyms(
    entities: &mut [ResolutionEntity],
    unbound: Vec<StoredEdge>,
    fqns: &HashMap<Uuid, String>,
    names: &BTreeSet<String>,
) -> Vec<StoredEdge> {
    let mut by_source: HashMap<Uuid, &mut ResolutionEntity> = entities
        .iter_mut()
        .map(|entity| (entity.uuid, entity))
        .collect();
    unbound
        .into_iter()
        .filter(|edge| {
            if names.contains(&edge.target_name) {
                return true;
            }
            let Some(source) = by_source.get_mut(&edge.source) else {
                return true;
            };
            let homonym = source.relationships.iter().position(|(target, rel_type)| {
                rel_type.to_string() == edge.rel_type && fqns.get(target) == Some(&edge.target_fqn)
            });
            match homonym {
                Some(index) => {
                    source.relationships.remove(index);
                    false
                }
                None => true,
            }
        })
        .collect()
}

/// The `candidates` mentioning what `changed`, and the others.
fn files_mentioning(
    candidates: Vec<PathBuf>,
    changed: &ChangedDeclarations,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mentions = Mentions::of(changed);
    candidates.into_par_iter().partition(|path| {
        std::fs::read(path)
            .is_ok_and(|bytes| mentions.found_in(&String::from_utf8_lossy(&bytes), path))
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

    fn declaration(file: &str, fqn: &str, kind: &str, signature: &str) -> Declaration {
        Declaration {
            file_path: file.to_string(),
            fqn: fqn.to_string(),
            name: fqn.rsplit('.').next().unwrap_or(fqn).to_string(),
            kind: kind.to_string(),
            signature: signature.to_string(),
            default_export: String::new(),
            alias_module_path: String::new(),
        }
    }

    fn changed(before: &[Declaration], after: &[Declaration]) -> ChangedDeclarations {
        ChangedDeclarations::between(
            &before.iter().cloned().collect(),
            &after.iter().cloned().collect(),
        )
    }

    fn mentions(changed: &ChangedDeclarations, file: &str, text: &str) -> bool {
        Mentions::of(changed).found_in(text, Path::new(file))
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
        let route = declaration("a.py", "GET /items", "http_endpoint", "");
        let helper = BTreeSet::from(["helper".to_string()]);
        let none =
            |before: &[Declaration], after: &[Declaration]| changed(before, after).is_empty();
        assert!(none(
            &[keep.clone(), old.clone()],
            &[old.clone(), keep.clone()]
        ));
        let heading = declaration("README.md", "helper", "markdown_section", "");
        let after = [keep.clone(), route, heading];
        assert!(none(std::slice::from_ref(&keep), &after));
        for after in [vec![], vec![new], vec![moved]] {
            assert_eq!(changed(std::slice::from_ref(&old), &after).names, helper);
        }
        assert_eq!(changed(&[], &[old]).names, helper);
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
            ("runner.rerun(run_all)", false),
            ("", false),
        ] {
            assert_eq!(mentions(&changed, "app.py", text), expected, "{text}");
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
            ("app.js", "import f from 'a';", false, false),
            ("app.py", "x = './a.js'", false, false),
        ] {
            assert_eq!(mentions(&direct, importer, text), of_direct, "{text}");
            assert_eq!(mentions(&index, importer, text), of_index, "{text}");
        }
        assert!(changed(&[module("a.js", "one")], &[module("a.js", "one")]).is_empty());
    }

    /// A Python class is called by its name, its constructor never named.
    #[test]
    fn a_python_constructor_changes_its_class() {
        let init = declaration("m.py", "Outer.Worker.__init__", "python_method", "(self)");
        let changed = changed(&[], &[init]);
        assert_eq!(changed.rebased, BTreeSet::from(["Worker".to_string()]));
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

    /// A type given other supertypes changes what its subtypes inherit; one
    /// written as before does not, a supertype no file declares being only a
    /// name to look up.
    #[test]
    fn supertypes_are_compared_with_the_linked_ones() {
        let stored: Supertypes = [("Same", "Base"), ("Moved", "Old"), ("Dropped", "Base")]
            .into_iter()
            .map(|(fqn, supertype)| {
                let key = ("app.py".to_string(), fqn.to_string());
                (key, BTreeSet::from([supertype.to_string()]))
            })
            .collect();
        let reindexed = [
            parsed("Same", &["models.Base"]),
            parsed("Moved", &["New"]),
            parsed("Dropped", &[]),
            parsed("External", &["Exception"]),
            parsed("Plain", &[]),
        ];
        let edit = |fqn: &str, removed: bool, added: &[&str]| {
            let added = added.iter().map(|name| name.to_string()).collect();
            (fqn.to_string(), SupertypeEdit { removed, added })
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
        let mut rebased = BTreeSet::from(["Base".to_string()]);
        let below = BTreeSet::from(["Last".to_string(), "Middle".to_string()]);
        assert_eq!(subtypes_of(entities.iter(), &mut rebased), below);
        assert!(subtypes_of(entities.iter(), &mut rebased).is_empty());

        let class = declaration("lib.py", "lib.Base", "python_class", "");
        let removed = changed(&[class], &[]);
        assert_eq!(removed.rebased, BTreeSet::from(["Base".to_string()]));
    }

    /// Only what differs is written: an edge the graph holds is not created
    /// again, and one no reference makes any more is deleted, whatever its
    /// target is named (`pet.getName()` once `Pet` is gone). Edges not bound
    /// by name stay, and so does the choice made among entities of one FQN.
    #[test]
    fn only_the_edges_that_differ_are_written() {
        let uuid = Uuid::from_u128;
        let edge = |rel_type: &str, target: u128, fqn: &str| StoredEdge {
            source: uuid(1),
            rel_type: rel_type.to_string(),
            target: uuid(target),
            target_name: fqn.rsplit('.').next().unwrap_or(fqn).to_string(),
            target_fqn: fqn.to_string(),
        };
        let calls = |targets: &[u128]| -> Vec<(Uuid, RelationshipType)> {
            targets
                .iter()
                .map(|target| (uuid(*target), RelationshipType::Calls))
                .collect()
        };
        let mut entities = [ResolutionEntity {
            uuid: uuid(1),
            relationships: [
                calls(&[2, 3, 4, 5]),
                vec![(uuid(6), RelationshipType::RoutesTo)],
            ]
            .concat(),
            ..parsed("Main", &[])
        }];
        let stored = HashSet::from([
            edge("CALLS", 2, "A.kept"),
            edge("CONTAINS", 9, "A.contained"),
            edge("ROUTES_TO", 6, "A.handler"),
            edge("CALLS", 10, "Named.getName"),
            edge("CALLS", 11, "Dup.same"),
            edge("CALLS", 12, "Dup.edited"),
        ]);
        let fqns = HashMap::from([
            (uuid(3), "A.added".to_string()),
            (uuid(4), "Dup.same".to_string()),
            (uuid(5), "Dup.edited".to_string()),
        ]);
        let names = BTreeSet::from(["added".to_string(), "edited".to_string()]);

        let unbound = keep_unstored(&mut entities, stored);
        let mut deleted: Vec<String> = keep_among_homonyms(&mut entities, unbound, &fqns, &names)
            .into_iter()
            .map(|edge| edge.target_fqn)
            .collect();
        deleted.sort();
        assert_eq!(deleted, ["Dup.edited", "Named.getName"]);
        assert_eq!(entities[0].relationships, calls(&[3, 5]));
    }
}
