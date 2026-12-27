//! Edges into the entities of files an incremental run re-indexes (issue #53).
//!
//! A modified file is deleted and parsed again, but the files that reference
//! it are not: their edges into it (`CALLS`, `REFERENCES`, `EXTENDS`, …) go
//! with the deleted entities. They are captured before the deletion and
//! re-pointed afterwards at the re-indexed entity with the same file, FQN,
//! kind and signature. When the file declares several of them, as the methods
//! of its objects may be, that is the one at the same place among them, or the
//! nearest one by line if it declares more or fewer than before. The run then
//! binds the references of this repository's own files again when a declaration
//! changed (`crate::pipeline::rebind`), which this module cannot do for the
//! files of other repositories: what follows is what their edges rely on.
//!
//! When the file no longer declares the target, or is gone, the edge follows
//! it to the file it moved to: one of the files the run re-indexed that did
//! not declare it before (issues #76, #176), else any file of the repository
//! declaring it, as a full run would bind the reference by its name. Not so
//! for JavaScript and TypeScript, whose references are bound through module
//! imports: a homonym of another module is not the target. When the file
//! declares it with another signature, the edge stays on it if its parameter
//! types are the same, or if it had no overload before nor after (issue
//! #193).
//!
//! An edge of another repository whose target is declared nowhere is not
//! dropped for good: it is recorded, a `LOST_EDGE` from its source to a
//! `:MissingEntity` holding the target's identity, and restored by the first
//! run that declares the target again (a file deleted then checked out, a
//! class cut from a file and pasted into another one a save later, issue
//! #182). Re-indexing the source deletes the record with it, since its
//! references are then resolved again.
//!
//! A full run (`--clean`, or no state on disk) deletes every entity of the
//! repository, and the repositories depending on it are not re-resolved:
//! their edges into it are captured before the wipe and re-pointed in the
//! same way, every file being re-indexed (issue #125).

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Context, Result};
use neo4rs::{BoltType, Query, query};

use super::GraphDb;
use super::upsert::create_relationship_chunk;

/// Edges recomputed by their own pass after every run.
const RECOMPUTED_EDGES: &[&str] = &["HTTP_CALLS"];

/// Edges re-pointed per query.
const RESTORE_BATCH: usize = 1000;

/// Languages whose references are bound through the module they import a
/// name from: an entity with the target's FQN in another file is another one.
const MODULE_BOUND_LANGUAGES: &[&str] = &["javascript", "typescript"];

/// An edge from outside the re-indexed files into one of their entities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingEdge {
    /// UUID of the entity the edge starts from, and its repository.
    pub source: String,
    pub source_repo: String,
    pub rel_type: String,
    /// Identity of the target entity, which survives its re-indexing.
    pub file_path: String,
    pub fqn: String,
    pub kind: String,
    /// `""` for an entity without a signature.
    pub signature: String,
    pub start_line: i64,
    /// The re-indexed files that declared the same entity before the run,
    /// `file_path` aside: it did not move to one of them.
    pub also_in: Vec<String>,
    /// How many entities of its file shared its FQN and kind before the run,
    /// itself included: 1 without an overload.
    pub overloads: i64,
    /// How many of those shared its signature too, and how many of them were
    /// above it.
    pub homonyms: i64,
    pub place: i64,
    /// Whether an earlier run lost the edge and recorded it.
    pub lost_earlier: bool,
}

/// Where the edges of one type are restored.
#[derive(Clone, Copy)]
struct Restoration<'a> {
    repo_name: &'a str,
    rel_type: &'a str,
    reindexed_files: &'a [String],
}

/// What became of the edges a run captured.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RestoredEdges {
    pub restored: usize,
    /// Edges of other repositories whose target is declared nowhere,
    /// recorded for a later run.
    pub lost: usize,
}

#[expect(
    async_fn_in_trait,
    reason = "async trait method is required for the db interfaces"
)]
pub trait IncomingEdgeExt {
    /// The edges from entities outside `file_paths` into entities of
    /// `file_paths` (repo-relative, in `repo_name`), and those of other
    /// repositories that an earlier run recorded as lost.
    async fn incoming_edges(
        &self,
        repo_name: &str,
        file_paths: &[String],
    ) -> Result<Vec<IncomingEdge>>;
    /// The edges from entities of other repositories into entities of
    /// `repo_name`, those recorded as lost included.
    async fn incoming_edges_from_other_repositories(
        &self,
        repo_name: &str,
    ) -> Result<Vec<IncomingEdge>>;
    /// Re-create `edges` towards the entities of `repo_name` they led to
    /// (see the module documentation), once `reindexed_files` are indexed,
    /// and record those whose target is declared nowhere.
    async fn restore_incoming_edges(
        &self,
        repo_name: &str,
        edges: &[IncomingEdge],
        reindexed_files: &[String],
    ) -> Result<RestoredEdges>;
}

impl IncomingEdgeExt for GraphDb {
    async fn incoming_edges(
        &self,
        repo_name: &str,
        file_paths: &[String],
    ) -> Result<Vec<IncomingEdge>> {
        const FROM_OTHER_FILES: &str =
            "NOT (src.repo_name = $repo_name AND src.file_path IN $file_paths)";
        const FROM_OTHER_REPOS: &str = "src.repo_name <> $repo_name";
        const IN_FILES: &str = "other.file_path IN $file_paths";
        let bind = |cypher: String| {
            query(&cypher)
                .param("repo_name", repo_name)
                .param("file_paths", file_paths)
        };
        let mut edges = Vec::new();
        if !file_paths.is_empty() {
            let into_files = format!("t.file_path IN $file_paths AND {FROM_OTHER_FILES}");
            edges = self
                .read_incoming_edges(bind(incoming_query(&into_files, IN_FILES)), false)
                .await
                .context("Failed to read the edges into re-indexed files")?;
        }
        edges.extend(
            self.read_incoming_edges(bind(lost_query(FROM_OTHER_REPOS, IN_FILES)), true)
                .await
                .context("Failed to read the lost edges")?,
        );
        Ok(edges)
    }

    async fn incoming_edges_from_other_repositories(
        &self,
        repo_name: &str,
    ) -> Result<Vec<IncomingEdge>> {
        const FROM_OTHER_REPOS: &str = "src.repo_name <> $repo_name";
        let bind = |cypher: String| query(&cypher).param("repo_name", repo_name);
        let mut edges = self
            .read_incoming_edges(bind(incoming_query(FROM_OTHER_REPOS, "true")), false)
            .await
            .context("Failed to read the edges from other repositories")?;
        edges.extend(
            self.read_incoming_edges(bind(lost_query(FROM_OTHER_REPOS, "true")), true)
                .await
                .context("Failed to read the lost edges from other repositories")?,
        );
        Ok(edges)
    }

    async fn restore_incoming_edges(
        &self,
        repo_name: &str,
        edges: &[IncomingEdge],
        reindexed_files: &[String],
    ) -> Result<RestoredEdges> {
        let mut outcome = RestoredEdges::default();
        for (rel_type, edges) in edges_by_type(edges) {
            let into = Restoration {
                repo_name,
                rel_type,
                reindexed_files,
            };
            for batch in edges.chunks(RESTORE_BATCH) {
                let lost = self
                    .restore_batch(into, batch)
                    .await
                    .with_context(|| format!("Failed to restore {rel_type} edges"))?;
                let found: Vec<&IncomingEdge> = batch
                    .iter()
                    .copied()
                    .filter(|edge| !lost.contains(edge))
                    .collect();
                self.write_lost_edges(
                    repo_name,
                    FORGET_QUERY,
                    found.iter().copied().filter(|edge| edge.lost_earlier),
                )
                .await
                .context("Failed to forget restored edges")?;
                // This repository's own references are bound again.
                let recorded = || {
                    lost.iter()
                        .copied()
                        .filter(|edge| edge.source_repo != repo_name)
                };
                self.write_lost_edges(repo_name, RECORD_QUERY, recorded())
                    .await
                    .context("Failed to record lost edges")?;
                outcome.restored += found.len();
                outcome.lost += recorded().count();
            }
        }
        self.graph
            .run(query(UNREFERENCED_QUERY).param("repo_name", repo_name))
            .await
            .context("Failed to delete unreferenced missing entities")?;
        Ok(outcome)
    }
}

impl GraphDb {
    /// The edges an [`incoming_query`] or a [`lost_query`] returns
    /// (`$recomputed` bound here).
    async fn read_incoming_edges(
        &self,
        incoming: Query,
        lost_earlier: bool,
    ) -> Result<Vec<IncomingEdge>> {
        let mut rows = self
            .graph
            .execute(
                incoming.param(
                    "recomputed",
                    RECOMPUTED_EDGES
                        .iter()
                        .map(|t| t.to_string())
                        .collect::<Vec<_>>(),
                ),
            )
            .await?;
        let mut edges = Vec::new();
        while let Some(row) = rows.next().await? {
            let (Ok(source), Ok(source_repo), Ok(rel_type), Ok(file_path), Ok(fqn), Ok(kind)) = (
                row.get::<String>("source"),
                row.get::<String>("source_repo"),
                row.get::<String>("rel_type"),
                row.get::<String>("file_path"),
                row.get::<String>("fqn"),
                row.get::<String>("kind"),
            ) else {
                continue;
            };
            edges.push(IncomingEdge {
                source,
                source_repo,
                rel_type,
                file_path,
                fqn,
                kind,
                signature: row.get::<String>("signature").unwrap_or_default(),
                start_line: row.get::<i64>("start_line").unwrap_or_default(),
                also_in: row.get::<Vec<String>>("also_in").unwrap_or_default(),
                overloads: row.get::<i64>("overloads").unwrap_or_default(),
                homonyms: row.get::<i64>("homonyms").unwrap_or_default(),
                place: row.get::<i64>("place").unwrap_or_default(),
                lost_earlier,
            });
        }
        Ok(edges)
    }

    /// Restore `edges`; returns those whose target was not found.
    async fn restore_batch<'a>(
        &self,
        into: Restoration<'_>,
        edges: &[&'a IncomingEdge],
    ) -> Result<Vec<&'a IncomingEdge>> {
        let missing = self.restore_same_identity(into, edges, false).await?;
        let missing = self.restore_edited_signature(into, &missing).await?;
        self.restore_same_identity(into, &missing, true).await
    }

    /// Point `edges` at the entities with the identity of their target, in
    /// its file or one it moved to, or with `anywhere` in any file; returns
    /// those left.
    async fn restore_same_identity<'a>(
        &self,
        into: Restoration<'_>,
        edges: &[&'a IncomingEdge],
        anywhere: bool,
    ) -> Result<Vec<&'a IncomingEdge>> {
        if edges.is_empty() {
            return Ok(Vec::new());
        }
        let reindexed: HashSet<&str> = into.reindexed_files.iter().map(String::as_str).collect();
        let params: Vec<HashMap<String, BoltType>> = indexed_params(edges, |edge, params| {
            params.insert(
                "not_moved_to".to_string(),
                not_moved_to(edge, &reindexed).to_vec().into(),
            );
        });
        let mut rows = self
            .graph
            .execute(
                query(&restore_query(into.rel_type))
                    .param("repo_name", into.repo_name)
                    .param("anywhere", anywhere)
                    .param(
                        "module_bound",
                        MODULE_BOUND_LANGUAGES
                            .iter()
                            .map(|language| language.to_string())
                            .collect::<Vec<_>>(),
                    )
                    .param("reindexed", into.reindexed_files.to_vec())
                    .param("edges", params),
            )
            .await?;
        let mut restored = HashSet::new();
        while let Some(row) = rows.next().await? {
            if let Ok(index) = row.get::<i64>("restored") {
                restored.insert(index as usize);
            }
        }
        Ok(left(edges, &restored))
    }

    /// Point `edges` at what the file of their target declares in its place,
    /// under another signature ([`redeclared_as`]); returns those left.
    async fn restore_edited_signature<'a>(
        &self,
        into: Restoration<'_>,
        edges: &[&'a IncomingEdge],
    ) -> Result<Vec<&'a IncomingEdge>> {
        if edges.is_empty() {
            return Ok(Vec::new());
        }
        let mut rows = self
            .graph
            .execute(
                query(REDECLARED_QUERY)
                    .param("repo_name", into.repo_name)
                    .param("edges", indexed_params(edges, |_, _| {})),
            )
            .await?;
        let mut declared: HashMap<usize, Vec<(String, String)>> = HashMap::new();
        while let Some(row) = rows.next().await? {
            if let (Ok(index), Ok(uuid), Ok(signature)) = (
                row.get::<i64>("index"),
                row.get::<String>("uuid"),
                row.get::<String>("signature"),
            ) {
                declared
                    .entry(index as usize)
                    .or_default()
                    .push((uuid, signature));
            }
        }
        let mut restored = HashSet::new();
        let mut pairs = Vec::new();
        for (index, candidates) in &declared {
            if let Some(edge) = edges.get(*index)
                && let Some(target) = redeclared_as(edge, candidates)
            {
                restored.insert(*index);
                pairs.push((edge.source.clone(), target.to_string()));
            }
        }
        if !pairs.is_empty() {
            create_relationship_chunk(self, into.rel_type, &pairs).await?;
        }
        Ok(left(edges, &restored))
    }

    /// Run `cypher` ([`RECORD_QUERY`] or [`FORGET_QUERY`]) on `edges`.
    async fn write_lost_edges<'a>(
        &self,
        repo_name: &str,
        cypher: &str,
        edges: impl Iterator<Item = &'a IncomingEdge>,
    ) -> Result<()> {
        let params: Vec<HashMap<String, BoltType>> = edges.map(edge_params).collect();
        if params.is_empty() {
            return Ok(());
        }
        self.graph
            .run(
                query(cypher)
                    .param("repo_name", repo_name)
                    .param("edges", params),
            )
            .await?;
        Ok(())
    }
}

/// The parameters of `edges`, each with its `index` and what `more` adds.
fn indexed_params(
    edges: &[&IncomingEdge],
    more: impl Fn(&IncomingEdge, &mut HashMap<String, BoltType>),
) -> Vec<HashMap<String, BoltType>> {
    edges
        .iter()
        .enumerate()
        .map(|(i, edge)| {
            let mut params = edge_params(edge);
            params.insert("index".to_string(), (i as i64).into());
            more(edge, &mut params);
            params
        })
        .collect()
}

/// The `edges` whose index is not among `restored`.
fn left<'a>(edges: &[&'a IncomingEdge], restored: &HashSet<usize>) -> Vec<&'a IncomingEdge> {
    edges
        .iter()
        .enumerate()
        .filter(|(i, _)| !restored.contains(i))
        .map(|(_, edge)| *edge)
        .collect()
}

/// The UUID of the target of `edge` among `declared`, the `(uuid,
/// signature)` its file now gives its FQN: the one with the same parameter
/// types, whatever their names, else the only one when it had no overload.
fn redeclared_as<'a>(edge: &IncomingEdge, declared: &'a [(String, String)]) -> Option<&'a str> {
    let name = edge.fqn.rsplit(['.', ':']).next().unwrap_or(&edge.fqn);
    let mut same_types = declared.iter().filter(|(_, signature)| {
        crate::pipeline::ingest::same_parameter_types(&edge.signature, signature, name)
    });
    match (same_types.next(), declared) {
        (Some((uuid, _)), _) => Some(uuid),
        (None, [(uuid, _)]) if edge.overloads == 1 => Some(uuid),
        _ => None,
    }
}

/// The re-indexed files the target of `edge` did not move to: those that
/// already declared it. None when this run deletes the file of the target,
/// whose edges then follow any declaration.
fn not_moved_to<'a>(edge: &'a IncomingEdge, reindexed: &HashSet<&str>) -> &'a [String] {
    if edge.lost_earlier || reindexed.contains(edge.file_path.as_str()) {
        &edge.also_in
    } else {
        &[]
    }
}

/// The edges into entities of `$repo_name` leaving the entities `sources`
/// selects (on `src`, `t` being the target), with the files `homonyms`
/// selects (on `other`) that declare the target too.
fn incoming_query(sources: &str, homonyms: &str) -> String {
    let tail = identity_columns(homonyms);
    format!(
        "MATCH (src:Entity)-[r]->(t:Entity)
         WHERE t.repo_name = $repo_name AND t.fqn IS NOT NULL
           AND {sources}
           AND NOT type(r) IN $recomputed
         WITH t, collect(DISTINCT [src.uuid, type(r), src.repo_name]) AS edges
         {tail}"
    )
}

/// [`incoming_query`] for the edges recorded as lost.
fn lost_query(sources: &str, homonyms: &str) -> String {
    let tail = identity_columns(homonyms);
    format!(
        "MATCH (t:MissingEntity {{repo_name: $repo_name}})<-[r:LOST_EDGE]-(src:Entity)
         WHERE {sources}
         WITH t, collect(DISTINCT [src.uuid, r.rel_type, src.repo_name]) AS edges
         {tail}"
    )
}

/// The rows of `t` and its `edges`, `[source, type, source repository]`.
fn identity_columns(homonyms: &str) -> String {
    format!(
        "OPTIONAL MATCH (other:Entity {{repo_name: $repo_name, fqn: t.fqn}})
         WHERE other.kind = t.kind AND other.file_path <> t.file_path
           AND coalesce(other.signature, '') = coalesce(t.signature, '')
           AND {homonyms}
         WITH t, edges, collect(DISTINCT other.file_path) AS also_in
         OPTIONAL MATCH (o:Entity {{repo_name: $repo_name, fqn: t.fqn}})
         WHERE o.kind = t.kind AND o.file_path = t.file_path
         WITH t, edges, also_in, coalesce(t.overloads, count(o)) AS overloads,
              collect(CASE WHEN coalesce(o.signature, '') = coalesce(t.signature, '')
                           THEN o.start_line END) AS lines
         WITH t, edges, also_in, overloads, size(lines) AS homonyms,
              size([line IN lines WHERE line < t.start_line]) AS place
         UNWIND edges AS edge
         RETURN edge[0] AS source, edge[1] AS rel_type, edge[2] AS source_repo,
                t.file_path AS file_path, t.fqn AS fqn, t.kind AS kind,
                coalesce(t.signature, '') AS signature, t.start_line AS start_line,
                also_in, overloads, homonyms, place"
    )
}

/// Record edges whose target is declared nowhere.
const RECORD_QUERY: &str = "UNWIND $edges AS e
     MATCH (src:Entity {uuid: e.source})
     MERGE (t:MissingEntity {repo_name: $repo_name, file_path: e.file_path, fqn: e.fqn,
                             kind: e.kind, signature: e.signature})
     ON CREATE SET t.start_line = e.start_line, t.overloads = e.overloads
     MERGE (src)-[:LOST_EDGE {rel_type: e.rel_type}]->(t)";

/// Delete the record of restored edges.
const FORGET_QUERY: &str = "UNWIND $edges AS e
     MATCH (src:Entity {uuid: e.source})-[r:LOST_EDGE {rel_type: e.rel_type}]->
           (t:MissingEntity {repo_name: $repo_name, file_path: e.file_path, fqn: e.fqn,
                             kind: e.kind, signature: e.signature})
     DELETE r";

/// Delete the missing entities no lost edge of another repository leads to:
/// its sources were all re-indexed or deleted, or are this repository's own,
/// which 1.33.0 recorded too.
const UNREFERENCED_QUERY: &str = "MATCH (t:MissingEntity {repo_name: $repo_name})
     WHERE NOT EXISTS {
         MATCH (t)<-[:LOST_EDGE]-(src:Entity) WHERE src.repo_name <> $repo_name
     }
     DETACH DELETE t";

/// What the file of each edge's target declares under its FQN.
const REDECLARED_QUERY: &str = "UNWIND $edges AS e
     MATCH (t:Entity {repo_name: $repo_name, fqn: e.fqn})
     WHERE t.kind = e.kind AND t.file_path = e.file_path
     RETURN e.index AS index, t.uuid AS uuid, coalesce(t.signature, '') AS signature
     ORDER BY index, t.start_line, uuid";

/// `edges` grouped by relationship type, types that are not plain Cypher
/// identifiers left out (they are interpolated into the query).
fn edges_by_type(edges: &[IncomingEdge]) -> BTreeMap<&str, Vec<&IncomingEdge>> {
    let mut grouped: BTreeMap<&str, Vec<&IncomingEdge>> = BTreeMap::new();
    for edge in edges.iter().filter(|e| is_rel_type(&e.rel_type)) {
        grouped
            .entry(edge.rel_type.as_str())
            .or_default()
            .push(edge);
    }
    grouped
}

fn is_rel_type(rel_type: &str) -> bool {
    !rel_type.is_empty()
        && rel_type
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn edge_params(edge: &IncomingEdge) -> HashMap<String, BoltType> {
    HashMap::from([
        ("source".to_string(), edge.source.clone().into()),
        ("rel_type".to_string(), edge.rel_type.clone().into()),
        ("file_path".to_string(), edge.file_path.clone().into()),
        ("fqn".to_string(), edge.fqn.clone().into()),
        ("kind".to_string(), edge.kind.clone().into()),
        ("signature".to_string(), edge.signature.clone().into()),
        ("start_line".to_string(), edge.start_line.into()),
        ("overloads".to_string(), edge.overloads.into()),
        ("homonyms".to_string(), edge.homonyms.into()),
        ("place".to_string(), edge.place.into()),
    ])
}

/// Re-point each edge of type `rel_type` at the entity with the same
/// identity: in its file, the one at the same place when several match, or the
/// nearest by line when they are not as many as before, or when an earlier run
/// lost the edge; else in a file it may have moved to, else with `$anywhere` in
/// any other file unless the language binds references through module imports.
/// Of several files, the first by path is taken, as references are resolved
/// (issue #195). Each edge has its own subquery, since a file may declare
/// thousands with one identity. Returns the restored indices.
fn restore_query(rel_type: &str) -> String {
    format!(
        "UNWIND $edges AS e
         MATCH (src:Entity {{uuid: e.source}})
         CALL {{
             WITH e
             MATCH (t:Entity {{repo_name: $repo_name, fqn: e.fqn}})
             WHERE t.kind = e.kind AND coalesce(t.signature, '') = e.signature
             WITH e, t,
                  CASE WHEN t.file_path = e.file_path THEN 0
                       WHEN t.file_path IN $reindexed AND NOT t.file_path IN e.not_moved_to THEN 1
                       WHEN $anywhere AND NOT t.language IN $module_bound THEN 2
                  END AS rank
             WHERE rank IS NOT NULL
             WITH e, t, rank
             ORDER BY rank, t.file_path, t.start_line, t.uuid
             WITH e, collect(t) AS found, collect(CASE rank WHEN 0 THEN t END) AS in_file
             RETURN CASE
                 WHEN size(in_file) = 0 THEN found[0]
                 WHEN size(in_file) = e.homonyms AND e.place < e.homonyms THEN in_file[e.place]
                 ELSE reduce(nearest = in_file[0], t IN in_file |
                      CASE WHEN abs(t.start_line - e.start_line)
                                < abs(nearest.start_line - e.start_line)
                           THEN t ELSE nearest END)
             END AS target
         }}
         MERGE (src)-[:{rel_type}]->(target)
         RETURN e.index AS restored"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::graph::test_utils::connect_test_db;

    fn edge(rel_type: &str, source: &str) -> IncomingEdge {
        IncomingEdge {
            source: source.to_string(),
            source_repo: "consumer".to_string(),
            rel_type: rel_type.to_string(),
            file_path: "src/Ledger.java".to_string(),
            fqn: "com.x.Ledger.post".to_string(),
            kind: "method".to_string(),
            signature: "(String entry)".to_string(),
            start_line: 4,
            also_in: Vec::new(),
            overloads: 1,
            homonyms: 1,
            place: 0,
            lost_earlier: false,
        }
    }

    /// Issue #193: an edge stays on a target whose signature was edited:
    /// same parameter types under other names, or the only declaration of its
    /// FQN before and after. Which of several overloads a call reaches
    /// depends on its arguments, which an edge does not carry.
    #[test]
    fn an_edited_signature_keeps_its_target() {
        let declared = |signatures: &[&str]| -> Vec<(String, String)> {
            signatures
                .iter()
                .map(|s| (format!("uuid of {s}"), s.to_string()))
                .collect()
        };
        for (overloads, signatures, expected) in [
            (1, vec!["(String text)"], Some("(String text)")),
            (
                1,
                vec!["(String entry, int n)"],
                Some("(String entry, int n)"),
            ),
            (2, vec!["(int n)", "(String text)"], Some("(String text)")),
            (2, vec!["(int n)"], None),
            (1, vec!["(int n)", "(long n)"], None),
            (1, vec![], None),
        ] {
            let edge = IncomingEdge {
                overloads,
                ..edge("CALLS", "a")
            };
            assert_eq!(
                redeclared_as(&edge, &declared(&signatures)),
                expected.map(|s| format!("uuid of {s}")).as_deref(),
                "{signatures:?}"
            );
        }
    }

    /// Issue #176: a declaration moves to a re-indexed file that did not
    /// have it, not to one that already declared a homonym; issue #76: when
    /// its file is deleted, any re-indexed file will do. An edge lost by an
    /// earlier run never follows a homonym that was there all along.
    #[test]
    fn a_target_moves_to_a_file_newly_declaring_it() {
        let known = IncomingEdge {
            also_in: vec!["src/Old.java".to_string()],
            ..edge("CALLS", "a")
        };
        let modified = HashSet::from(["src/Ledger.java", "src/New.java", "src/Old.java"]);
        assert_eq!(not_moved_to(&known, &modified), ["src/Old.java"]);
        let deleted = HashSet::from(["src/New.java", "src/Old.java"]);
        assert!(not_moved_to(&known, &deleted).is_empty());
        let lost = IncomingEdge {
            lost_earlier: true,
            ..known
        };
        assert_eq!(not_moved_to(&lost, &deleted), ["src/Old.java"]);
    }

    #[test]
    fn edges_are_grouped_by_type_and_unsafe_types_dropped() {
        let edges = vec![
            edge("CALLS", "a"),
            edge("REFERENCES", "b"),
            edge("CALLS", "c"),
            edge("CALLS]->(x) DETACH DELETE x //", "d"),
            edge("", "e"),
        ];
        let grouped = edges_by_type(&edges);
        assert_eq!(
            grouped.keys().copied().collect::<Vec<_>>(),
            ["CALLS", "REFERENCES"]
        );
        let calls: Vec<&str> = grouped["CALLS"].iter().map(|e| e.source.as_str()).collect();
        assert_eq!(calls, ["a", "c"]);
    }

    /// The methods of two objects of a file may share their whole identity:
    /// lines inserted above them bring one to where the other was.
    #[test]
    fn restore_query_tells_homonyms_by_their_place() {
        let q = restore_query("CALLS");
        assert!(q.contains("MERGE (src)-[:CALLS]->(target)"));
        assert!(q.contains("{repo_name: $repo_name, fqn: e.fqn}"));
        assert!(q.contains("coalesce(t.signature, '') = e.signature"));
        // The target's own file first, then the files it may have moved to
        // (issues #76, #176).
        assert!(q.contains("WHEN t.file_path = e.file_path THEN 0"));
        assert!(q.contains("t.file_path IN $reindexed AND NOT t.file_path IN e.not_moved_to"));
        assert!(q.contains(
            "WHEN size(in_file) = e.homonyms AND e.place < e.homonyms THEN in_file[e.place]"
        ));
        assert!(q.contains("abs(nearest.start_line - e.start_line)"));
        let q = incoming_query("true", "true");
        assert!(q.contains("size([line IN lines WHERE line < t.start_line]) AS place"));
    }

    /// A run that failed once `f` was declared again, higher in its file, left
    /// the edges into it recorded as lost.
    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn a_lost_edge_is_restored_after_a_run_that_failed() {
        let graph_db = connect_test_db().await;
        let (repo_name, files) = ("lost-edge-test", ["a.py".to_string()]);
        let run = async |cypher: &str| {
            let written = graph_db.graph.run(query(cypher).param("repo", repo_name));
            written.await.expect("the test graph is written");
        };
        let wipe = "MATCH (n) WHERE n.repo_name STARTS WITH $repo DETACH DELETE n";
        run(wipe).await;
        run(
            "CREATE (:Entity {uuid: $repo + '-f', repo_name: $repo, file_path: 'a.py', fqn: 'f',
                              kind: 'python_function', signature: '()', start_line: 5})
             CREATE (:Entity {uuid: $repo + '-caller', repo_name: $repo + '-consumer'})
                    -[:LOST_EDGE {rel_type: 'CALLS'}]->
                    (:MissingEntity {repo_name: $repo, file_path: 'a.py', fqn: 'f',
                                     kind: 'python_function', signature: '()',
                                     start_line: 10, overloads: 1})",
        )
        .await;
        let edges = graph_db.incoming_edges(repo_name, &files).await;
        let edges = edges.expect("the lost edge is read");
        let restored = graph_db.restore_incoming_edges(repo_name, &edges, &files);
        let restored = restored.await.expect("the lost edge is restored");
        run(wipe).await;
        assert_eq!((restored.restored, restored.lost), (1, 0));
    }

    #[test]
    fn incoming_query_selects_the_sources_into_the_repository() {
        let q = incoming_query("src.repo_name <> $repo_name", "true");
        assert!(q.contains("WHERE t.repo_name = $repo_name AND t.fqn IS NOT NULL"));
        // Issue #125: a full run keeps the edges of the other repositories.
        assert!(q.contains("AND src.repo_name <> $repo_name"));
        assert!(q.contains("AND NOT type(r) IN $recomputed"));
        assert!(q.contains("collect(DISTINCT [src.uuid, type(r), src.repo_name]) AS edges"));
        // Issue #182: the recorded edges are read the same way.
        let q = lost_query("src.repo_name <> $repo_name", "true");
        assert!(q.contains("(t:MissingEntity {repo_name: $repo_name})<-[r:LOST_EDGE]-"));
        assert!(q.contains("collect(DISTINCT [src.uuid, r.rel_type, src.repo_name]) AS edges"));
    }

    #[test]
    fn recomputed_edges_are_not_captured() {
        assert!(RECOMPUTED_EDGES.contains(&"HTTP_CALLS"));
        assert!(is_rel_type("HTTP_CALLS") && is_rel_type("MACRO_CALLS"));
    }
}
