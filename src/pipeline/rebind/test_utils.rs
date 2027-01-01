//! What an incremental run binds again in a small source tree, told without a
//! database: see [`rerun`].

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::{ChangedDeclarations, Packages, UnchangedFiles, referring_to, supertype_edits};
use crate::cli_tools::kinds::TYPE_KINDS;
use crate::db::graph::{
    DeclaringFile, Placed, RustFile, RustFiles, Supertype, Supertypes, ToldTypes, with_owners,
};
use crate::models::{EntityKind, RelationshipType, ResolutionEntity};
use crate::pipeline::ingest::resolve_reference_intents;
use crate::pipeline::parser::ParseConfig;
use crate::pipeline::parser::test_utils::parse_repo;
use crate::pipeline::state::IndexState;

/// The files of a tree, by path.
pub(super) type Tree = BTreeMap<String, String>;

pub(super) fn parsed(tree: &Tree) -> Vec<ResolutionEntity> {
    let files: Vec<(&str, &str)> = tree.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    parse_repo(&files)
        .iter()
        .map(ResolutionEntity::from)
        .collect()
}

/// The edges of `entities`, by the file they leave, once a full index of them
/// linked them.
fn edges(entities: &[ResolutionEntity]) -> BTreeMap<String, BTreeSet<String>> {
    let places: HashMap<_, _> = entities
        .iter()
        .map(|e| (e.uuid, format!("{}#{}", e.file_path, e.fqn)))
        .collect();
    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for entity in entities {
        let to = entity.relationships.iter();
        let to =
            to.map(|(target, rel_type)| format!("{} {rel_type} {}", entity.fqn, places[target]));
        edges
            .entry(entity.file_path.clone())
            .or_default()
            .extend(to);
    }
    edges
}

/// The supertypes that the types of `entities`, linked by a full index, have in
/// the `files`, as the graph gives them.
fn linked_supertypes(entities: &[ResolutionEntity], is_read: impl Fn(&str) -> bool) -> Supertypes {
    let types: HashMap<_, _> = entities.iter().map(|e| (e.uuid, e)).collect();
    let mut supertypes = Supertypes::new();
    for entity in entities {
        let file = &entity.file_path;
        let linked = entity.relationships.iter().filter(|(_, rel_type)| {
            matches!(
                rel_type,
                RelationshipType::Extends | RelationshipType::Implements
            )
        });
        for (supertype, _) in linked.filter(|_| is_read(file) && !file.ends_with(".rs")) {
            let supertype = types[supertype];
            supertypes
                .entry((file.clone(), entity.fqn.clone()))
                .or_default()
                .insert(Supertype {
                    name: supertype.name.clone(),
                    fqn: supertype.fqn.clone(),
                    file_path: supertype.file_path.clone(),
                    repo_name: String::new(),
                });
        }
    }
    supertypes
}

/// The Rust files of `entities`, as the graph gives them.
pub(super) fn indexed(entities: &[ResolutionEntity]) -> RustFiles {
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
pub(super) fn rerun(before: &Tree, after: &Tree) -> [BTreeSet<String>; 3] {
    let is_unchanged = |file: &str| before.get(file) == after.get(file);
    let [mut was, mut is] = [before, after].map(parsed);
    let [old, reindexed] = [&was, &is].map(|entities| {
        let of_run = entities.iter().filter(|e| !is_unchanged(&e.file_path));
        of_run.cloned().collect::<Vec<_>>()
    });
    let told = [&old, &reindexed].map(|entities| {
        entities
            .iter()
            .filter_map(ToldTypes::of)
            .collect::<Vec<_>>()
    });
    let [old, new] =
        [&old, &reindexed].map(|entities| with_owners(entities.iter().map(Placed::from).collect()));
    let mut changed = ChangedDeclarations::between(&old, &new);
    changed.add_told_types(&told[0], &told[1]);
    if changed.needs_rust_files() {
        changed.follow_rust_files(&indexed(&is), &old, &new, false);
    }
    for entities in [&mut was, &mut is] {
        resolve_reference_intents(entities);
    }
    let [linked, relinked] =
        [&was, &is].map(|entities| linked_supertypes(entities, |file| !is_unchanged(file)));
    let types = is
        .iter()
        .filter(|e| TYPE_KINDS.contains(&e.kind.to_string().as_str()));
    let types = types.map(|e| e.name.clone()).collect();
    changed.add_supertype_edits(supertype_edits(&linked, &reindexed), &types);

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
    let mut entities = [reindexed, bound.entities].concat();
    let changed = ChangedDeclarations::to_homonyms(&linked, &relinked, &entities, &bound.rebased);
    let others = unchanged.without_those_of(&entities);
    let unchanged = unchanged.only(&others);
    let others = referring_to(changed, &entities, &packages, &unchanged);
    let others = runtime.block_on(others).expect("the other files");
    entities.extend(others.entities);
    let bound = entities.into_iter().map(|e| e.file_path);
    let bound: BTreeSet<String> = bound.filter(|file| is_unchanged(file)).collect();

    let [was, is] = [&was, &is].map(|entities| edges(entities));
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
