//! What the re-exports of the Rust files lead to, before a run and after it.
//!
//! `pub use crate::alpha::*;` names nothing of what it brings: a file calling
//! `open` through it may mention neither `alpha` nor the module holding that
//! line, whose names another glob brings in turn (issue #303). So every
//! re-export is followed as the resolver follows it, with those the files of
//! the run wrote before it and with those they write now. The names of the
//! paths that lead elsewhere are the ones the unchanged files may be bound
//! otherwise by: none, when an edit gives the same things in another way.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::{identifiers, names_of_path};
use crate::db::graph::{Declaration, RustFile, RustFiles};
use crate::models::RustFileFacts;
use crate::pipeline::ingest::{
    CompiledFiles, Reexports, Targets, WrittenPath, crate_of, package_of, simple_name,
};
use crate::pipeline::parser::languages::rust::{OR, USED_AS};

/// What the path of a glob re-export ends with, after that of its module.
const GLOB_OF: &str = "::*";

/// Any name a module may give, after its path: no item is called so.
const ANY_OF: &str = "::_";

/// What a path starts with in place of the modules the file is below.
const KEYWORDS: [&str; 3] = ["crate", "self", "super"];

/// What the unchanged files may refer to otherwise.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Elsewhere {
    /// The names given to something else by a re-export writing them.
    pub(super) names: BTreeSet<String>,
    /// The types told of by a path that leads elsewhere, whatever path others
    /// name them by: one that implements a trait, or is another name of a
    /// type, or has methods in a block written of that path.
    pub(super) types: BTreeSet<String>,
    pub(super) brought: Brought,
}

/// The names that glob re-exports bring from elsewhere, which only the code
/// going through one of their modules has.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Brought {
    names: BTreeSet<String>,
    through: Modules,
    /// The modules any name may be another one of: those that have the names
    /// of a crate outside the index, or no longer.
    open: Modules,
}

/// Modules, as the files going through them tell: by one of their names, or by
/// a keyword in a file below one.
#[derive(Debug, Default, PartialEq, Eq)]
struct Modules {
    names: BTreeSet<String>,
    /// The directories of the crates whose roots are among them: the path of
    /// a file does not name its crate.
    crates: BTreeSet<String>,
}

impl Brought {
    pub(super) fn is_empty(&self) -> bool {
        self.names.is_empty() && self.open.names.is_empty()
    }

    /// Whether `text`, the content of `file`, may refer to one of the names.
    pub(super) fn is_used_in(&self, text: &str, file: &str) -> bool {
        let Some(module) = file.strip_suffix(".rs").filter(|_| !self.is_empty()) else {
            return false;
        };
        let words: HashSet<&str> = identifiers(text).collect();
        let has_one = |names: &BTreeSet<String>| names.iter().any(|n| words.contains(n.as_str()));
        let has_keyword = KEYWORDS.iter().any(|keyword| words.contains(keyword));
        let is_below = |modules: &Modules| {
            module.split('/').any(|part| modules.names.contains(part))
                || modules.crates.iter().any(|root| file.starts_with(root))
        };
        let goes_through =
            |modules: &Modules| has_one(&modules.names) || (has_keyword && is_below(modules));
        (has_one(&self.names) && goes_through(&self.through)) || goes_through(&self.open)
    }
}

/// Whether `fact`, one of a Rust file ([`crate::models::RustFileFacts`]),
/// gives a path to what others declare: `qa::prelude::*=qa::store`.
pub(super) fn is_reexport(fact: &str) -> bool {
    let Some((path, target)) = fact.split_once('=') else {
        return false;
    };
    // `qa::Store::describe=qa::Store`: a method of the trait.
    let is_of_trait = simple_name(target).starts_with(char::is_uppercase)
        && path
            .strip_prefix(target)
            .is_some_and(|rest| rest.starts_with("::"));
    !path.is_empty() && !path.ends_with(USED_AS) && !fact.contains(' ') && !is_of_trait
}

/// The paths of the types and traits `fact` tells of, when it is no re-export:
/// `qa::Reel` and `qa::Tape` for `qa::Reel::&=qa::Tape`, `qa::Store` and
/// `qa::Disk` for `qa::Disk::load=qa::Store for qa::Disk`.
fn types_told(fact: &str) -> impl Iterator<Item = &str> {
    let (path, told) = fact.split_once('=').unwrap_or_default();
    let used = path.strip_suffix(USED_AS).into_iter();
    used.chain(told.split(" for "))
        .filter(|path| !path.is_empty())
}

/// What a Rust file says, with its path: none for what [`Targets`] tells.
type Said = (String, String);

/// The Rust files of an index, a binary having a crate of its own as for the
/// resolver ([`Targets`]).
struct Index {
    /// What they say for others, before a run and after it.
    said: [Vec<Said>; 2],
    /// The FQNs they declare, before or after.
    fqns: Vec<String>,
    crates: HashSet<String>,
}

impl Index {
    /// That of `rust`, whose files of the run declared `before`, then `after`.
    fn new(
        rust: &RustFiles,
        before: &BTreeSet<Declaration>,
        after: &BTreeSet<Declaration>,
    ) -> Self {
        let mut compiled = CompiledFiles::new();
        for found in &rust.files {
            if let Some(path) = &found.file.path {
                let file = compiled.entry(path).or_default();
                if !found.file.facts.targets.is_empty() {
                    file.targets = &found.file.facts.targets;
                }
                if !found.included_sources.is_empty() {
                    file.included = &found.included_sources;
                }
            }
        }
        let targets = Targets::of(&compiled);
        let said = |files: &[RustFile]| -> Vec<Said> {
            let told = files.iter().zip(targets.told_by(files));
            let told = told.flat_map(|(file, facts)| {
                let path = file.path.clone().unwrap_or_default();
                let facts = facts.reexports.into_iter().chain(facts.trait_methods);
                facts.map(move |fact| (path.clone(), fact))
            });
            told.collect()
        };
        let of_run = before.iter().chain(after);
        let of_run: HashSet<&str> = of_run.map(|found| found.file_path.as_str()).collect();
        let files = rust.files.iter().map(|found| &found.file);
        let is_other =
            |file: &&RustFile| !of_run.contains(file.path.as_deref().unwrap_or_default());
        let mut of_others = said(&files.filter(is_other).cloned().collect::<Vec<_>>());
        let given = targets.reexports().iter().cloned();
        of_others.extend(given.map(|fact| (String::new(), fact)));
        let said = [before, after].map(|declared| {
            let of_run: Vec<RustFile> = declared.iter().map(file_of).collect();
            let of_run = said(&of_run);
            of_others.iter().cloned().chain(of_run).collect()
        });
        let declared = rust.files.iter().flat_map(|found| {
            let path = found.file.path.as_deref();
            found.declared.iter().map(move |fqn| (path, fqn))
        });
        let removed = before.iter().map(|d| (Some(d.file_path.as_str()), &d.fqn));
        let fqns = declared.chain(removed).map(|(path, fqn)| match path {
            Some(path) => targets.fqn(path, fqn).into_owned(),
            None => fqn.clone(),
        });
        let fqns: Vec<String> = fqns.collect();
        // A library may be called otherwise than its package.
        let of_fqns = fqns.iter().filter(|fqn| fqn.contains("::"));
        let of_fqns = of_fqns.map(|fqn| crate_of(fqn).to_string());
        let crates = rust.packages.iter().cloned().chain(of_fqns).collect();
        Self { said, fqns, crates }
    }
}

/// The file of `declared`, with the paths it tells when that one holds them.
fn file_of(declared: &Declaration) -> RustFile {
    // Not the functions of other languages: `c_add`, `c rs_add=qa::rs_add`.
    let is_of_paths = |fact: &&String| {
        let given = fact.split_once('=').map(|(given, _)| given);
        given.is_some_and(|given| !given.contains(' '))
    };
    let facts = declared.rust_facts.iter().filter(is_of_paths).cloned();
    let is_path = |fact: &String| is_reexport(fact) || fact.contains(USED_AS);
    let (reexports, trait_methods) = facts.partition(is_path);
    RustFile {
        path: Some(declared.file_path.clone()),
        facts: RustFileFacts {
            reexports,
            trait_methods,
            ..RustFileFacts::default()
        },
    }
}

/// Where the paths of an [`Index`] lead, before a run and after it.
struct Paths<'a> {
    before: Reexports,
    after: Reexports,
    crates: &'a HashSet<String>,
    /// What is declared, before or after: the entities, with the modules and
    /// the types around them.
    declared: HashSet<&'a str>,
    /// What a re-export gives to something else.
    given: BTreeSet<&'a str>,
    /// The modules with a glob, each with the directories of its files.
    globs: BTreeMap<&'a str, BTreeSet<&'a str>>,
}

impl<'a> Paths<'a> {
    fn of(index: &'a Index) -> Self {
        let [before, after] = [&index.said[0], &index.said[1]].map(|said| {
            let facts = said.iter().map(|(_, fact)| fact);
            Reexports::new(facts.filter(|fact| is_reexport(fact)))
        });
        let declared = index.fqns.iter().flat_map(|fqn| with_paths_around(fqn));
        let mut paths = Self {
            before,
            after,
            crates: &index.crates,
            declared: declared.collect(),
            given: BTreeSet::new(),
            globs: BTreeMap::new(),
        };
        let said = index.said.iter().flatten();
        for (file, fact) in said.filter(|(_, fact)| is_reexport(fact)) {
            let written = fact.split_once('=').map_or("", |(written, _)| written);
            for path in written.split(OR) {
                if let Some(module) = path.strip_suffix(GLOB_OF) {
                    let directory = file.rfind('/').map_or("", |end| &file[..=end]);
                    paths.globs.entry(module).or_default().insert(directory);
                } else {
                    paths.given.insert(path);
                }
            }
        }
        paths
    }

    /// What `read` tells of the path `written`, before and after.
    fn both<T>(&self, written: &str, read: impl Fn(WrittenPath<'_>) -> T) -> [T; 2] {
        [&self.before, &self.after].map(|reexports| {
            read(WrittenPath {
                path: written,
                reexports,
                crates: self.crates,
            })
        })
    }

    /// The paths `written` leads to, before and after.
    fn followed(&self, written: &str) -> [Vec<String>; 2] {
        self.both(written, |path| path.followed().collect())
    }

    /// Whether a name the index does not declare by its path, `written`, is
    /// looked for elsewhere in the crate before the run or after it alone.
    fn is_opened(&self, written: &str) -> bool {
        let [before, after] = self.both(written, |path| path.is_of_index());
        before != after
    }

    /// Whether what is written `written`, or below it, may be bound otherwise.
    fn leads_elsewhere(&self, written: &str) -> bool {
        let below = format!("{written}{ANY_OF}");
        let [before, after] = self.followed(&below);
        if before == after {
            return false;
        }
        let [before, after] = self.followed(written).map(|mut followed| {
            followed.retain(|path| self.declared.contains(path.as_str()));
            followed
        });
        before != after || self.is_opened(written) || self.is_opened(&below)
    }

    /// The modules with a glob whose names come from others than before, each
    /// with the modules giving them.
    fn modules_elsewhere(&self) -> Vec<(&'a str, BTreeSet<String>)> {
        let modules = self.globs.keys().filter_map(|module| {
            let [before, after] = self.followed(&format!("{module}{ANY_OF}"));
            let is_same = before == after;
            let sources = before.into_iter().chain(after).filter(|_| !is_same);
            let sources = sources.filter_map(|path| Some(path.strip_suffix(ANY_OF)?.to_string()));
            let sources: BTreeSet<String> = sources.collect();
            (!is_same).then_some((*module, sources))
        });
        modules.collect()
    }

    /// `modules`, with the other names re-exports give them.
    fn as_named(&self, modules: &BTreeSet<&str>) -> Modules {
        let leads_to_one = |path: &&&str| {
            let mut followed = self.followed(path).into_iter().flatten();
            followed.any(|path| modules.contains(path.as_str()))
        };
        let renamed = self.given.iter().filter(|_| !modules.is_empty());
        let named = modules.iter().chain(renamed.filter(leads_to_one));
        let roots = modules.iter().filter(|module| !module.contains("::"));
        let directories = roots.filter_map(|root| self.globs.get(root)).flatten();
        // The root of a binary is written as that of its package.
        let name = |path: &&str| match path.rsplit_once("::") {
            Some((_, name)) => name.to_string(),
            None => package_of(path).to_string(),
        };
        Modules {
            names: named.map(name).collect(),
            crates: directories.map(|root| root.to_string()).collect(),
        }
    }
}

/// What differs for the files a run left unchanged once those it re-indexed,
/// which declared `before`, declare `after`. `rust` holds every file as the run
/// left it. Nothing tells what globs brought `after_unfinished_run`: any name.
pub(super) fn elsewhere(
    rust: &RustFiles,
    before: &BTreeSet<Declaration>,
    after: &BTreeSet<Declaration>,
    after_unfinished_run: bool,
) -> Elsewhere {
    let index = Index::new(rust, before, after);
    let paths = Paths::of(&index);

    let given = paths.given.iter().copied();
    let mut changed: BTreeSet<String> = given
        .filter(|path| paths.leads_elsewhere(path))
        .map(str::to_string)
        .collect();
    let names = changed.iter().map(|path| simple_name(path).to_string());
    let mut found = Elsewhere {
        names: names.collect(),
        ..Elsewhere::default()
    };
    let brought = brought_paths(&paths);
    let (mut through, mut open) = (BTreeSet::new(), BTreeSet::new());
    for (module, paths_of_module) in brought {
        if after_unfinished_run || paths.is_opened(&format!("{module}{ANY_OF}")) {
            open.insert(module);
        }
        if !paths_of_module.is_empty() {
            through.insert(module);
        }
        let names = paths_of_module
            .iter()
            .map(|path| simple_name(path).to_string());
        found.brought.names.extend(names);
        changed.extend(paths_of_module);
    }
    found.brought.through = paths.as_named(&through);
    found.brought.open = paths.as_named(&open);
    found.types = types_elsewhere(&found, &changed, &index.said, &paths);
    found
}

/// The paths of the modules and types around what `path` names, then it.
fn with_paths_around(path: &str) -> impl Iterator<Item = &str> {
    let around = path.match_indices("::").map(|(end, _)| &path[..end]);
    around.chain([path])
}

/// The paths that globs give to something else, by the module holding them,
/// for each one whose names come from others than before.
fn brought_paths<'a>(paths: &Paths<'a>) -> Vec<(&'a str, Vec<String>)> {
    let modules = paths.modules_elsewhere();
    // What each source gives: what it declares, and what it re-exports.
    let sources = modules.iter().flat_map(|(_, sources)| sources);
    let mut names: HashMap<&str, BTreeSet<&str>> = sources
        .map(|source| (source.as_str(), BTreeSet::new()))
        .collect();
    for path in paths.declared.iter().chain(&paths.given) {
        if let Some((module, name)) = path.rsplit_once("::")
            && let Some(names) = names.get_mut(module)
        {
            names.insert(name);
        }
    }
    let brought = modules.iter().map(|(module, sources)| {
        let given = sources.iter().flat_map(|source| &names[source.as_str()]);
        let given: BTreeSet<String> = given.map(|name| format!("{module}::{name}")).collect();
        let elsewhere = given.into_iter().filter(|path| paths.leads_elsewhere(path));
        (*module, elsewhere.collect())
    });
    brought.collect()
}

/// The [`Elsewhere::types`]: those the facts tell of by a path that leads
/// elsewhere, or tell otherwise since the run, those with a block written
/// through one of the `changed` paths, and those used as one of them.
fn types_elsewhere(
    found: &Elsewhere,
    changed: &BTreeSet<String>,
    said: &[Vec<Said>; 2],
    paths: &Paths<'_>,
) -> BTreeSet<String> {
    let [before, after] = [&said[0], &said[1]].map(|facts| {
        let facts = facts.iter().map(|(_, fact)| fact.as_str());
        facts
            .filter(|fact| !is_reexport(fact))
            .collect::<BTreeSet<&str>>()
    });
    let facts: BTreeSet<&str> = before.union(&after).copied().collect();
    let names = [
        &found.names,
        &found.brought.names,
        &found.brought.open.names,
    ];
    let mentions_one =
        |fact: &str| identifiers(fact).any(|word| names.iter().any(|names| names.contains(word)));
    let of_facts = facts.iter().filter(|fact| {
        before.contains(*fact) != after.contains(*fact)
            || (mentions_one(fact) && types_told(fact).any(|path| paths.leads_elsewhere(path)))
    });
    // The methods of `impl crate::prelude::Disk {}` are declared below that path.
    let of_blocks = paths.declared.iter().copied().filter(|path| {
        simple_name(path).starts_with(char::is_uppercase)
            && with_paths_around(path).any(|around| changed.contains(around))
            && paths.leads_elsewhere(path)
    });
    let types = of_facts.flat_map(|fact| types_told(fact)).chain(of_blocks);
    let mut types: BTreeSet<&str> = types.flat_map(names_of_path).collect();
    let used = facts.iter().filter_map(|fact| fact.split_once('='));
    let mut used: Vec<(&str, &str)> = used
        .filter_map(|(path, told)| Some((path.strip_suffix(USED_AS)?, told)))
        .collect();
    loop {
        let is_one = |(_, told): &(&str, &str)| names_of_path(told).any(|n| types.contains(n));
        let (as_one, others): (Vec<_>, Vec<_>) = used.into_iter().partition(is_one);
        if as_one.is_empty() {
            return types.into_iter().map(str::to_string).collect();
        }
        types.extend(as_one.iter().flat_map(|(path, _)| names_of_path(path)));
        used = others;
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ChangedDeclarations, Packages, UnchangedFiles, referring_to};
    use super::*;
    use crate::db::graph::{DeclaringFile, Placed, with_owners};
    use crate::models::{EntityKind, ResolutionEntity};
    use crate::pipeline::ingest::resolve_reference_intents;
    use crate::pipeline::parser::ParseConfig;
    use crate::pipeline::parser::test_utils::parse_repo;
    use crate::pipeline::state::IndexState;

    /// The files of a tree, by path.
    type Tree = BTreeMap<String, String>;

    const MANIFEST: &str = "[package]\nname = \"qa\"\nversion = \"0.1.0\"\n";

    /// What the modules `alpha` and `beta` of the trees both declare.
    const TWIN: &str = "pub fn open() {}
        pub struct Disk;
        impl Disk { pub fn spin(&self) {} }
        pub trait Store { fn load(&self) {} }
        pub mod sub { pub fn deep() {} }
        macro_rules! check { () => {}; }
        pub(crate) use check;";

    /// A crate whose root brings in its prelude, and the prelude the names of
    /// the module `$M`: `files` gives what others hold, or the same ones
    /// (`<module>: <text> | <path>: <text>`).
    fn tree(files: &str) -> Tree {
        let modules = "pub mod alpha; pub mod beta; pub mod prelude; pub mod inner; pub mod app;";
        let mut tree: Tree = [
            ("Cargo.toml", MANIFEST),
            ("src/alpha.rs", TWIN),
            ("src/beta.rs", TWIN),
            ("src/lib.rs", "pub use prelude::*;"),
            ("src/prelude.rs", "pub use crate::$M::*;"),
            ("src/app.rs", "use crate::open; pub fn run() { open(); }"),
        ]
        .map(|(path, text)| (path.to_string(), text.to_string()))
        .into();
        for (name, text) in files.split(" | ").filter_map(|file| file.split_once(": ")) {
            let is_path = name.contains(['/', '.']);
            let path = if is_path {
                name.to_string()
            } else {
                format!("src/{name}.rs")
            };
            tree.insert(path, text.to_string());
        }
        let root = tree.get_mut("src/lib.rs").expect("the root");
        *root = format!("{modules} {root}");
        tree
    }

    /// `tree` with `module` for `$M`, or without the lines naming it.
    fn naming(module: Option<&str>, tree: &Tree) -> Tree {
        let files = tree.iter().map(|(path, text)| {
            let lines = text.split_inclusive(';');
            let kept = lines.filter(|line| module.is_some() || !line.contains("$M"));
            let text = kept.collect::<String>();
            (path.clone(), text.replace("$M", module.unwrap_or_default()))
        });
        files.collect()
    }

    fn parsed(tree: &Tree) -> Vec<ResolutionEntity> {
        let files: Vec<(&str, &str)> = tree.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
        parse_repo(&files)
            .iter()
            .map(ResolutionEntity::from)
            .collect()
    }

    /// The edges a full index of `entities` makes, by the file they leave.
    fn edges(mut entities: Vec<ResolutionEntity>) -> BTreeMap<String, BTreeSet<String>> {
        resolve_reference_intents(&mut entities);
        let fqns: HashMap<_, _> = entities.iter().map(|e| (e.uuid, e.fqn.clone())).collect();
        let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for entity in &entities {
            let to = entity.relationships.iter();
            let to =
                to.map(|(target, rel_type)| format!("{} {rel_type} {}", entity.fqn, fqns[target]));
            edges
                .entry(entity.file_path.clone())
                .or_default()
                .extend(to);
        }
        edges
    }

    /// The Rust files of `entities`, as the graph gives them.
    fn indexed(entities: &[ResolutionEntity]) -> RustFiles {
        let mut rust = RustFiles::default();
        for entity in entities {
            if entity.kind == EntityKind::CargoPackage {
                rust.packages.insert(entity.name.clone());
            } else if entity.file_path.ends_with(".rs") {
                rust.files.push(DeclaringFile {
                    file: RustFile {
                        path: Some(entity.file_path.clone()),
                        facts: entity.rust_file.clone(),
                    },
                    declared: vec![entity.fqn.clone()],
                    included_sources: entity.included_sources.clone(),
                });
            }
        }
        rust
    }

    /// What a run tells of `before` edited into `after`: the unchanged files it
    /// binds again, those a full index gives other edges, and these edges in
    /// the files it leaves aside.
    fn rerun(before: &Tree, after: &Tree) -> [BTreeSet<String>; 3] {
        let is_unchanged = |file: &str| before.get(file) == after.get(file);
        let [was, is] = [before, after].map(parsed);
        let [old, reindexed] = [&was, &is].map(|entities| {
            let of_run = entities.iter().filter(|e| !is_unchanged(&e.file_path));
            of_run.cloned().collect::<Vec<_>>()
        });
        let [old, new] = [&old, &reindexed]
            .map(|entities| with_owners(entities.iter().map(Placed::from).collect()));
        let mut changed = ChangedDeclarations::between(&old, &new);
        if changed.needs_rust_files() {
            changed.follow_rust_files(&indexed(&is), &old, &new, false);
        }

        let root = tempfile::tempdir().expect("a temporary directory");
        let mut state = IndexState::default();
        let mut paths = Vec::new();
        for (file, text) in after {
            let path = root.path().join(file);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("the directory");
            std::fs::write(&path, text).expect("the file");
            if is_unchanged(file) {
                let hash = IndexState::hash_bytes(text.as_bytes());
                state.file_hashes.insert(file.clone(), hash);
                paths.push(path);
            }
        }
        let unchanged = UnchangedFiles {
            paths: &paths,
            state: &state,
            parse_cfg: ParseConfig {
                repo_root: root.path().to_path_buf(),
                repo_path: Some(root.path().to_string_lossy().into_owned()),
                repo_name: "probe".to_string(),
                ..ParseConfig::default()
            },
            threads: 1,
        };
        // The parser blocks the thread it is called from.
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let packages = Packages::default();
        let bound = referring_to(changed, &reindexed, &packages, &unchanged);
        let bound = runtime.block_on(bound).expect("the files bound again");
        let bound: BTreeSet<String> = bound.into_iter().map(|e| e.file_path).collect();

        let [was, is] = [was, is].map(edges);
        let other = is.iter().filter(|(file, _)| is_unchanged(file));
        let other: BTreeMap<&String, Vec<&String>> = other
            .map(|(file, edges)| (file, was[file].symmetric_difference(edges).collect()))
            .filter(|(_, edges): &(_, Vec<_>)| !edges.is_empty())
            .collect();
        let left = other.iter().filter(|(file, _)| !bound.contains(**file));
        let left = left
            .flat_map(|(_, edges)| edges)
            .map(|edge| edge.to_string());
        let left = left.collect();
        [
            bound,
            other.keys().map(|file| file.to_string()).collect(),
            left,
        ]
    }

    /// How `run` gets the names of the module `$M`: what the files of a
    /// [`tree`] hold.
    const FORMS: &[(&str, &str)] = &[
        ("two globs", ""),
        (
            "three globs",
            "prelude: pub use crate::inner::*; | inner: pub use crate::$M::*;",
        ),
        (
            "a cycle of globs",
            "prelude: pub use crate::inner::*; pub use crate::$M::*; \
                 | inner: pub use crate::prelude::*; pub use crate::*;",
        ),
        ("a glob over a name", "prelude: pub use crate::$M::open;"),
        ("a name over a glob", "lib: pub use prelude::open;"),
        (
            "another name over a glob",
            "lib: pub use prelude::open as start; | app: pub fn run() { crate::start(); }",
        ),
        (
            "another name over a name",
            "lib: pub use prelude::open as start; | prelude: pub use crate::$M::open; \
                 | app: use crate::start; pub fn run() { start(); }",
        ),
        (
            "a glob over another name",
            "prelude: pub use crate::$M::open as start; \
                 | app: use crate::*; pub fn run() { start(); }",
        ),
        (
            "pub(crate)",
            "lib: pub(crate) use prelude::*; | prelude: pub(crate) use crate::$M::*; \
                 | app: use super::*; pub fn run() { open(); }",
        ),
        (
            "another name of a module",
            "lib: pub use prelude::now; | prelude: pub use crate::$M as now; \
                 | app: pub fn run() { crate::now::open(); }",
        ),
        (
            "a glob of another name of a module",
            "lib: pub use inner::*; | inner: pub use crate::prelude::now::*; \
                 | prelude: pub use crate::$M as now;",
        ),
        (
            "a glob of a module another one brings",
            "lib: pub use inner::*; | inner: pub use crate::prelude::sub::*; \
                 | app: pub fn run() { crate::deep(); }",
        ),
        (
            "the module itself",
            "app: use crate::prelude::*; pub fn run() { open(); }",
        ),
        (
            "a macro",
            "app: use crate::check; pub fn run() { check!(); }",
        ),
        (
            "a type",
            "app: use super::Disk; pub fn run(disk: &Disk) { disk.spin(); }",
        ),
        (
            "an alias",
            "inner: pub type Reel = crate::Disk; \
                 | app: use crate::inner::Reel; pub fn run(it: &Reel) { it.spin(); }",
        ),
        (
            "a value named after an alias of the edited file",
            "prelude: pub use crate::$M::*; pub type Reel = Disk; \
                 | app: pub fn run() { let reel = make(); reel.spin(); }",
        ),
        (
            "a trait implemented elsewhere",
            "inner: pub struct Tape; impl crate::Store for Tape {} \
                 | app: use crate::{alpha, beta, inner::Tape}; use alpha::Store as _; \
                 use beta::Store as _; pub fn run(it: &Tape) { it.load(); }",
        ),
        (
            "a value named after a type with that trait",
            "inner: pub struct BigTape; impl crate::Store for BigTape {} \
                 | app: pub fn run() { let big_tape = make(); big_tape.load(); }",
        ),
        (
            "a block of a type brought in",
            "inner: impl crate::Disk { pub fn wind(&self) {} } \
                 | app: use crate::alpha::Disk; pub fn run(it: &Disk) { it.wind(); }",
        ),
        (
            "another crate",
            "app:  | other/Cargo.toml: [package]\nname = \"other\"\nversion = \"0.1.0\"\n \
                 | other/src/lib.rs: use qa::prelude::*; pub fn run() { open(); }",
        ),
    ];

    /// Issue #303: what `run` refers to, once the module `$M` is another one,
    /// is no longer brought in, or is again.
    #[test]
    fn what_is_brought_in_is_bound_as_by_a_full_index() {
        for (form, files) in FORMS {
            binds_as_a_full_index(form, files);
        }
    }

    /// Checks that the unchanged files of the [`tree`] of `files` get the edges
    /// of a full index once the module `$M` is another one, is no longer named,
    /// or is again.
    fn binds_as_a_full_index(form: &str, files: &str) {
        let tree = tree(files);
        let [alpha, beta, none] =
            [Some("alpha"), Some("beta"), None].map(|module| naming(module, &tree));
        for (edit, before, after) in [
            ("switched", &alpha, &beta),
            ("removed", &alpha, &none),
            ("added", &none, &alpha),
        ] {
            let [bound, other, left] = rerun(before, after);
            assert!(!other.is_empty(), "{form}, {edit}: nothing to bind again");
            assert!(
                left.is_empty(),
                "{form}, {edit}: {left:?} left, {bound:?} bound"
            );
        }
    }

    /// How a value that `run` calls has the methods the module `$M` declares:
    /// what the files it does not name hold.
    const TRAITS: &[(&str, &str)] = &[
        (
            "a block of the type",
            "inner: pub struct Tape; impl crate::$M::Store for Tape {}",
        ),
        (
            "a block in another file than the type",
            "inner: pub mod kinds; impl crate::$M::Store for kinds::Tape {} \
                 | src/inner/kinds.rs: pub struct Tape;",
        ),
        (
            "a block of what the type derefs to",
            "inner: pub mod kinds; impl crate::$M::Store for kinds::Film {} \
                 | src/inner/kinds.rs: pub struct Film; pub struct Tape; \
                 impl std::ops::Deref for Tape { type Target = Film; }",
        ),
        (
            "a block of the type an alias names",
            "inner: pub mod kinds; impl crate::$M::Store for kinds::Film {} \
                 | src/inner/kinds.rs: pub struct Film; pub type Tape = Film;",
        ),
        (
            "a block of any type",
            "inner: pub struct Tape; impl<T> crate::$M::Store for T {}",
        ),
        (
            "a block of a primitive type",
            "inner: impl crate::$M::Store for str {} \
                 | app: use crate::prelude::*; pub fn run(it: &String) { it.load(); }",
        ),
        ("a supertrait", "inner: pub trait Tape: crate::$M::Store {}"),
        (
            "what the type derefs to, an alias",
            "inner: pub mod kinds; pub type Film = crate::$M::Disk; \
                 | src/inner/kinds.rs: pub struct Tape; \
                 impl std::ops::Deref for Tape { type Target = super::Film; } \
                 | app: pub fn run() { let tape = make(); tape.spin(); }",
        ),
    ];

    /// Issue #308: what a trait gives the values named after a type, once the
    /// type has another trait, has it no longer, or has it again.
    #[test]
    fn what_a_trait_gives_is_bound_as_by_a_full_index() {
        let scope = "prelude: pub use crate::alpha::*; pub use crate::beta::*; \
             | app: use crate::prelude::*; pub fn run() { let tape = make(); tape.load(); }";
        for (form, files) in TRAITS {
            binds_as_a_full_index(form, &format!("{scope} | {files}"));
        }
    }

    /// An edit binds again the files it may bind otherwise, not every one going
    /// through the module.
    #[test]
    fn few_files_are_bound_again() {
        let tree = tree(
            "inner: pub use crate::alpha::*; \
             | hidden: pub fn only() {} \
             | idle: use crate::prelude::*; pub fn idle() {} \
             | src/outer/mod.rs: mod leaf; mod calm; \
             | src/outer/leaf.rs: use super::*; pub fn run() { open(); } \
             | src/outer/calm.rs: use super::*; pub fn rest() {} \
             | only: use crate::prelude::*; pub fn run() { only(); }",
        );
        for (file, before, after, expected) in [
            // The same names, by another path.
            (
                "prelude",
                "pub use crate::alpha::*;",
                "pub use super::alpha::*;",
                vec![],
            ),
            (
                "prelude",
                "pub use crate::alpha::*;",
                "pub use crate::inner::*;",
                vec![],
            ),
            // Those that say one of the names, and `crate` or `super`.
            (
                "prelude",
                "pub use crate::alpha::*;",
                "pub use crate::beta::*;",
                vec!["alpha", "app", "beta", "outer/leaf"],
            ),
            // What a module without files below imports for itself is its own.
            (
                "idle",
                "use crate::alpha::*;",
                "use crate::beta::*;",
                vec![],
            ),
            (
                "outer/mod",
                "mod leaf;\nmod calm;\nuse crate::alpha::*;",
                "mod leaf;\nmod calm;\nuse crate::beta::*;",
                vec!["outer/leaf"],
            ),
            // `only` was maybe one of `std::fmt`.
            (
                "prelude",
                "pub use crate::alpha::*; pub use std::fmt::*;",
                "pub use crate::alpha::*;",
                vec![
                    "alpha",
                    "app",
                    "beta",
                    "idle",
                    "inner",
                    "lib",
                    "only",
                    "outer/calm",
                    "outer/leaf",
                ],
            ),
        ] {
            let path = |name: &str| format!("src/{name}.rs");
            let [was, is] = [before, after].map(|text| {
                let mut edited = tree.clone();
                edited.insert(path(file), text.to_string());
                edited
            });
            let [bound, _, left] = rerun(&was, &is);
            let expected: BTreeSet<String> = expected.into_iter().map(path).collect();
            assert_eq!(bound, expected, "{before} -> {after}");
            assert!(left.is_empty(), "{before} -> {after}: {left:?} left");
        }
    }

    /// Issue #297: a binary has the names of its own root, then those of the
    /// library beside it.
    #[test]
    fn a_binary_follows_its_own_root() {
        let main = "mod alpha; mod beta; mod tool; use alpha::*; fn main() { tool::run(); }";
        let before = tree(&format!(
            "lib: pub use beta::*; | main: {main} \\
             | tool: use crate::open; pub fn run() {{ open(); }}"
        ));
        for edited in [
            main.replace("use alpha::*; ", ""),
            main.replace("use alpha", "use beta"),
        ] {
            let mut after = before.clone();
            after.insert("src/main.rs".to_string(), edited.clone());
            let [_, other, left] = rerun(&before, &after);
            assert!(other.contains("src/tool.rs"), "{edited}: {other:?}");
            assert!(left.is_empty(), "{edited}: {left:?} left");
        }
    }

    /// Nothing tells what the globs of a file brought before a run that did not
    /// end: whatever goes through them is bound again.
    #[test]
    fn an_unfinished_run_opens_the_modules_with_a_glob() {
        let entities = parsed(&naming(Some("beta"), &tree("")));
        let of_prelude = entities.iter().filter(|e| e.file_path == "src/prelude.rs");
        let after = with_owners(of_prelude.map(Placed::from).collect());
        for (after_unfinished_run, expected) in [(false, false), (true, true)] {
            let rust = indexed(&entities);
            let found = elsewhere(&rust, &BTreeSet::new(), &after, after_unfinished_run);
            let text = "use crate::prelude::*; pub fn run() { close(); }";
            let is_used = found.brought.is_used_in(text, "src/app.rs");
            assert_eq!(is_used, expected, "{after_unfinished_run}");
        }
    }

    #[test]
    fn a_reexport_is_told_from_the_other_facts() {
        for (fact, expected) in [
            ("qa::prelude::*=qa::store", true),
            ("qa::*=qa::prelude", true),
            ("qa::Shop=qa::store::Store", true),
            ("qa::prelude::Any=ext::*::Any|qa::?::Any", true),
            ("qa::sys=qa::unix", true),
            ("qa::check=qa::macros::check", true),
            // A module named after the one it is in.
            ("qa::store::now=qa::store", true),
            // A method of a trait, one of an `impl` block, the block itself.
            ("qa::Store::describe=qa::Store", false),
            ("qa::Disk::load=qa::Store for qa::Disk", false),
            ("=qa::Store for qa::Disk", false),
            ("qa::Reel::&=qa::Disk", false),
            ("c_add", false),
            ("c rs_add=qa::rs_add", false),
        ] {
            assert_eq!(is_reexport(fact), expected, "{fact}");
        }
    }
}
