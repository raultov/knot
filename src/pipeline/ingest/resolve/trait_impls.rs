//! `IMPLEMENTS` edges from the Rust types to the traits they implement.
//!
//! `impl Store for Disk {}` may be written in another file than `Disk`, and
//! `Store` declared in a third one (issue #198). An incremental run
//! re-indexes any of them alone, so the edges are not resolved with the
//! references of its files: they are made again after every run from the
//! implementations each file of the repository recorded, and those the graph
//! holds are compared with them.

use std::collections::{BTreeSet, HashSet};

use anyhow::Result;
use tracing::info;
use uuid::Uuid;

use super::rust_paths::{Reexports, WrittenPath, simple_name};
use crate::config::Config;
use crate::db::graph::{
    GraphDb, RustTypeRow, StoredEdge, TraitImplExt, TraitImplInputs, UpsertExt,
};

/// Make the `IMPLEMENTS` edges of the Rust types of `cfg`'s repository those
/// its files write, and give those that a binary declares the members of its
/// own crate alone (issue #297).
pub async fn link_trait_impls(graph_db: &GraphDb, cfg: &Config) -> Result<()> {
    let repos = super::repos_in_scope(cfg, &super::auto_dependencies(graph_db, cfg).await);
    let inputs = graph_db.trait_impl_inputs(&cfg.repo_name, &repos).await?;
    let (added, stale) = differences(&inputs);
    if !added.is_empty() || !stale.is_empty() {
        info!(
            "Rust trait implementations: {} edge(s) to create, {} to delete",
            added.len(),
            stale.len()
        );
    }
    graph_db.write_trait_impls(&added, &stale).await?;
    graph_db.link_members(&cfg.repo_name, &inputs.members).await
}

/// The `(type, trait)` edges the graph lacks, and those it holds that no
/// file writes. None of the latter while a file has not recorded its
/// implementations: it may be the one that writes them.
fn differences(inputs: &TraitImplInputs) -> (Vec<(Uuid, Uuid)>, Vec<StoredEdge>) {
    let reexports = Reexports::new(&inputs.reexports);
    let written: BTreeSet<(Uuid, Uuid)> = inputs
        .trait_impls
        .iter()
        .filter_map(|recorded| implementation(recorded, inputs, &reexports))
        .collect();
    let stored: HashSet<(Uuid, Uuid)> = inputs
        .stored
        .iter()
        .map(|edge| (edge.source, edge.target))
        .collect();
    let added = written.iter().filter(|edge| !stored.contains(edge));
    let stale = inputs
        .stored
        .iter()
        .filter(|edge| inputs.complete && !written.contains(&(edge.source, edge.target)));
    (added.copied().collect(), stale.cloned().collect())
}

/// The `(type, trait)` edge of `recorded`, `<trait> for <type>`. `None` when
/// the index does not hold both, or for a type of another repository, whose
/// edges are its own.
fn implementation(
    recorded: &str,
    inputs: &TraitImplInputs,
    reexports: &Reexports,
) -> Option<(Uuid, Uuid)> {
    let (implemented, self_type) = recorded.split_once(" for ")?;
    let implemented = declared(implemented, inputs, reexports, |found| found.is_trait)?;
    let self_type = declared(self_type, inputs, reexports, |found| !found.is_trait)
        .filter(|found| found.is_local)?;
    Some((self_type.uuid, implemented.uuid))
}

/// The type or trait `path` names among those `accepts` keeps
/// ([`WrittenPath::find`]), or that the alias `path` names is another name of.
fn declared<'a>(
    path: &str,
    inputs: &'a TraitImplInputs,
    reexports: &Reexports,
    accepts: impl Fn(&RustTypeRow) -> bool,
) -> Option<&'a RustTypeRow> {
    let of_name = |name: &str| {
        let named = inputs.types.get(name).into_iter().flatten();
        named.filter(|found| accepts(found))
    };
    let named = |path: &str, exact: &dyn Fn(&str) -> Option<&'a RustTypeRow>| {
        let written = WrittenPath {
            path,
            reexports,
            crates: &inputs.crates,
        };
        written.find(exact, |name| {
            of_name(name).map(|found| found.fqn.as_str()).collect()
        })
    };
    let exact = |fqn: &str| of_name(simple_name(fqn)).find(|found| found.fqn == fqn);
    named(path, &|fqn| {
        exact(fqn).or_else(|| match reexports.used_as(fqn) {
            [target] => named(target, &exact),
            _ => None,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISK: u128 = 1;
    const MEMORY: u128 = 2;
    const TAPE: u128 = 3;
    const OTHER_TAPE: u128 = 4;
    const FOREIGN: u128 = 5;
    const STORE: u128 = 10;
    const ERROR: u128 = 11;
    const LIB_STORE: u128 = 12;
    const LIB_LOAD: u128 = 13;

    /// Two crates, `qa` and `qa_util`, and the dependency `lib`.
    fn inputs(trait_impls: &[&str]) -> TraitImplInputs {
        let mut inputs = TraitImplInputs {
            trait_impls: trait_impls.iter().map(|s| s.to_string()).collect(),
            complete: true,
            crates: ["qa", "qa_util", "lib"].map(str::to_string).into(),
            ..TraitImplInputs::default()
        };
        for (uuid, fqn, is_trait, is_local) in [
            (DISK, "qa::model::Disk", false, true),
            (MEMORY, "qa::store::Memory", false, true),
            (TAPE, "qa::tape::Tape", false, true),
            (OTHER_TAPE, "qa::old::Tape", false, true),
            (FOREIGN, "lib::Foreign", false, false),
            (STORE, "qa::store::Store", true, true),
            (ERROR, "qa::error::Error", true, true),
            (LIB_STORE, "lib::store::Store", true, false),
            (LIB_LOAD, "lib::load::Load", true, false),
        ] {
            let name = fqn.rsplit("::").next().unwrap_or(fqn);
            let row = RustTypeRow {
                uuid: Uuid::from_u128(uuid),
                fqn: fqn.to_string(),
                is_trait,
                is_local,
            };
            inputs.types.entry(name.to_string()).or_default().push(row);
        }
        inputs
    }

    fn edge(source: u128, target: u128) -> StoredEdge {
        StoredEdge {
            source: Uuid::from_u128(source),
            rel_type: "IMPLEMENTS".to_string(),
            target: Uuid::from_u128(target),
        }
    }

    #[test]
    fn implementations_are_linked_by_fqn() {
        for (recorded, expected) in [
            ("qa::store::Store for qa::model::Disk", Some((DISK, STORE))),
            // Both re-exported at the root of the crate.
            ("qa::Store for qa::Disk", Some((DISK, STORE))),
            // Brought in by glob imports, or nothing tells from where.
            (
                "qa::store::*::Store for qa::model::*::Disk",
                Some((DISK, STORE)),
            ),
            ("qa::?::Error for qa::?::Memory", Some((MEMORY, ERROR))),
            ("lib::Load for qa::store::Memory", Some((MEMORY, LIB_LOAD))),
            ("lib::Store for qa::model::Disk", Some((DISK, LIB_STORE))),
            // A crate giving another's as its own, and an alias.
            ("qa_util::Error for qa::Shared", Some((DISK, ERROR))),
            // A module of a glob import (`use super::*; impl store::Store`).
            (
                "qa::*::error::Error|error::Error for qa::tape::Tape",
                Some((TAPE, ERROR)),
            ),
            // No trait.
            ("qa::store::Memory for qa::model::Disk", None),
            // Homonyms: two types, or a trait of a crate outside the index.
            ("qa::store::Store for qa::Tape", None),
            ("std::error::Error for qa::model::Disk", None),
            ("qa::store::Store for qa::store::Missing", None),
            // The edges of a dependency's type are its own.
            ("qa::store::Store for lib::Foreign", None),
            ("malformed", None),
        ] {
            let expected = expected.map(|(s, t)| (Uuid::from_u128(s), Uuid::from_u128(t)));
            let reexports = Reexports::new(&[
                "qa_util::Error=qa::error::Error".to_string(),
                "qa::Shared::&=qa::model::Disk".to_string(),
            ]);
            let found = implementation(recorded, &inputs(&[]), &reexports);
            assert_eq!(found, expected, "{recorded}");
        }
    }

    /// Issue #219: the trait a `pub use` names is told from its homonyms.
    #[test]
    fn a_reexported_trait_is_not_its_homonym() {
        let mut inputs = inputs(&[]);
        let homonym = RustTypeRow {
            uuid: Uuid::from_u128(99),
            fqn: "qa::other::Store".to_string(),
            is_trait: true,
            is_local: true,
        };
        inputs
            .types
            .entry("Store".to_string())
            .or_default()
            .push(homonym);
        let expected = Some((Uuid::from_u128(DISK), Uuid::from_u128(STORE)));
        for recorded in [
            "qa::prelude::Store for qa::model::Disk",
            "qa::prelude::*::Store for qa::model::Disk",
            "qa::prelude::Shop for qa::model::Disk",
        ] {
            let none = Reexports::default();
            assert_eq!(implementation(recorded, &inputs, &none), None);
            let reexports = Reexports::new(&[
                "qa::prelude::Store=qa::store::Store".to_string(),
                "qa::prelude::Shop=qa::store::Store".to_string(),
            ]);
            assert_eq!(implementation(recorded, &inputs, &reexports), expected);
        }
    }

    /// The edges follow the files: an implementation removed from one deletes
    /// its edge, unless another file still writes it or did not record its
    /// implementations.
    #[test]
    fn only_the_differences_are_written() {
        let mut inputs = inputs(&[
            "qa::store::Store for qa::store::Memory",
            "qa::store::Store for qa::model::Disk",
            "qa::Store for qa::model::Disk",
        ]);
        inputs.stored = HashSet::from([edge(MEMORY, STORE), edge(MEMORY, ERROR)]);
        let added = vec![(Uuid::from_u128(DISK), Uuid::from_u128(STORE))];
        assert_eq!(
            differences(&inputs),
            (added.clone(), vec![edge(MEMORY, ERROR)])
        );
        inputs.complete = false;
        assert_eq!(differences(&inputs), (added, vec![]));
    }
}
