mod builders;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use tracing::info;

use crate::config::Config;
use crate::db::graph::{
    BuildDependencyRow, DeleteExt, GraphDb, ProjectIdentityRow, RepoDependency, RepoIdentity,
    RepoQueryExt, UpsertExt,
};
use crate::models::{EntityKind, ResolutionEntity};
use builders::{Builders, is_unpublished};

pub async fn link_cross_repo_dependencies(
    entities: &[ResolutionEntity],
    graph_db: &GraphDb,
    cfg: &Config,
) -> Result<()> {
    let project_identities = identity_candidates(
        entities,
        graph_db.find_project_identities(&cfg.repo_name).await?,
    );

    let primary = select_primary_identity(&project_identities, &cfg.repo_path);
    if let Some(primary) = primary {
        let build_system = parse_build_system_from_fqn(&primary.fqn);
        let (group_id, artifact_id) = parse_artifact_identity(&primary.fqn, build_system);
        let version = parse_version_from_signature(&primary.signature);
        graph_db
            .upsert_repository(&cfg.repo_name, build_system, group_id, artifact_id, version)
            .await?;
    } else {
        // No manifest declares an identity, in the batch or in the graph,
        // which holds those of every unchanged file: one stored on the
        // node comes from a manifest since deleted or gitignored (issue
        // #185).
        graph_db.upsert_repository_node(&cfg.repo_name).await?;
    }

    let known_as = primary.map(|primary| primary.fqn.clone());
    let artifacts = published_artifacts(known_as, &project_identities);
    link_dependencies(&cfg.repo_name, &artifacts, graph_db).await
}

/// The ends of an edge: the consumer, and the repository it depends on.
type Edge<'a> = (&'a str, &'a str);

/// What tells an edge. Of several, the first in this order counts: what the
/// consumer itself declares, then the first by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Told<'a> {
    /// See [`RepoDependency::by_fixtures`].
    by_fixtures: bool,
    /// The name of the dependency, as it is declared.
    declared_as: &'a str,
}

/// Gives `repo_name`, which builds `artifacts`, the edges its declarations
/// tell, and gives theirs to the repositories that declare one of them, or did
/// until this run. Net contract: after a run of either side of a dependency,
/// the edges are those a run of the consumer gives (issue #296).
///
/// All of it is read from the graph, not from what the run indexed: the
/// manifests it did not re-parse are what makes re-indexing a consumer create
/// edges to a library indexed afterwards.
async fn link_dependencies(
    repo_name: &str,
    artifacts: &BTreeSet<String>,
    graph_db: &GraphDb,
) -> Result<()> {
    let declaring = find_declaring(repo_name, artifacts, graph_db).await?;
    let linked = graph_db
        .find_dependency_edges(&[repo_name.to_string()], 1, true)
        .await?;
    let consumers: BTreeSet<String> = declaring
        .into_iter()
        .flatten()
        .map(|(consumer, _)| consumer)
        .chain(linked.into_iter().map(|edge| edge.consumer))
        .chain([repo_name.to_string()])
        .collect();
    let consumers: Vec<String> = consumers.into_iter().collect();

    let declared = graph_db.find_declared_dependencies(&consumers).await?;
    let builders = find_builders(declared.iter().map(|(_, named)| named), graph_db).await?;
    let with_own = with_own_manifest(graph_db.find_manifests(&consumers).await?);
    let told = told_edges(&declared, &builders, &with_own);
    let stored = graph_db.find_dependency_edges(&consumers, 1, false).await?;
    for ((consumer, on), told) in changes(repo_name, artifacts, &builders, &told, &stored) {
        if let Some(told) = told {
            graph_db
                .upsert_repo_dependency(consumer, on, told.by_fixtures)
                .await?;
            info!(
                "Cross-repo link: '{consumer}' -> '{on}' (via build dependency: {})",
                told.declared_as
            );
        } else {
            graph_db.delete_repo_dependency(consumer, on).await?;
            info!("Cross-repo link removed: '{consumer}' -> '{on}' (no dependency is on it)");
        }
    }
    Ok(())
}

/// The repositories with a manifest outside their tests, fixtures and examples.
/// `manifests` gives all of theirs, each after its repository.
fn with_own_manifest(manifests: Vec<(String, String)>) -> BTreeSet<String> {
    let own = manifests
        .into_iter()
        .filter(|(_, manifest)| !is_unpublished(manifest));
    own.map(|(repo_name, _)| repo_name).collect()
}

/// Whether `dependency` is none of `consumer` itself: only its tests, fixtures
/// and examples declare it (issue #311). A repository that is not one of those
/// `with_own` manifests holds examples alone, and has their dependencies.
fn is_of_fixtures(
    consumer: &str,
    dependency: &BuildDependencyRow,
    with_own: &BTreeSet<String>,
) -> bool {
    with_own.contains(consumer) && dependency.manifests.iter().all(|file| is_unpublished(file))
}

/// The edges that what each repository has `declared` tells.
fn told_edges<'a>(
    declared: &'a [(String, BuildDependencyRow)],
    builders: &'a Builders,
    with_own: &BTreeSet<String>,
) -> BTreeMap<Edge<'a>, Told<'a>> {
    let mut edges = BTreeMap::new();
    for (consumer, dependency) in declared {
        if let Some(on) = builders.repository_of(consumer, dependency)
            && on != consumer
        {
            let told = Told {
                by_fixtures: is_of_fixtures(consumer, dependency, with_own),
                declared_as: &dependency.name,
            };
            let first = edges.entry((consumer.as_str(), on)).or_insert(told);
            *first = told.min(*first);
        }
    }
    edges
}

/// What a run of `repo_name`, which builds `artifacts`, writes for the edges
/// `stored` to be those `told`: each one that is missing, that nothing tells any
/// more or that is of the other type, with what tells it now.
fn changes<'a>(
    repo_name: &str,
    artifacts: &BTreeSet<String>,
    builders: &Builders,
    told: &BTreeMap<Edge<'a>, Told<'a>>,
    stored: &'a [RepoDependency],
) -> BTreeMap<Edge<'a>, Option<Told<'a>>> {
    let ends = |edge: &'a RepoDependency| (edge.consumer.as_str(), edge.on.as_str());
    let wrong = stored.iter().filter(|edge| {
        let told = told.get(&ends(edge));
        told.is_none_or(|told| told.by_fixtures != edge.by_fixtures)
    });
    let wrong = changeable(repo_name, artifacts, builders, wrong.map(ends));
    let stored: BTreeSet<Edge> = stored.iter().map(ends).collect();
    let missing = told.keys().filter(|edge| !stored.contains(edge));
    wrong
        .into_iter()
        .chain(missing.copied())
        .map(|edge| (edge, told.get(&edge).copied()))
        .collect()
}

/// Those of `edges` that a run of `repo_name`, which builds `artifacts`, can
/// change: its own, those into it, and those into the others that build the
/// same. The other edges of a consumer are left to its own run: it may be going
/// on, with some of its declarations not in the graph yet.
fn changeable<'a>(
    repo_name: &str,
    artifacts: &BTreeSet<String>,
    builders: &Builders,
    edges: impl Iterator<Item = Edge<'a>>,
) -> Vec<Edge<'a>> {
    let build_the_same: BTreeSet<&str> = artifacts
        .iter()
        .flat_map(|artifact| builders.building(artifact))
        .collect();
    edges
        .filter(|(consumer, on)| {
            [*consumer, *on].contains(&repo_name) || build_the_same.contains(on)
        })
        .collect()
}

/// The `ProjectIdentity` candidates of a run: the batch's and those the
/// graph holds for the manifests it did not re-parse. Ranking them together
/// makes an incremental run pick what a full run picks: a nested module's
/// manifest edited alone used to become the repository's identity (issue
/// #135). The batch was ingested before linking, so its entities are in
/// `stored` too; a duplicate does not change the pick.
fn identity_candidates(
    entities: &[ResolutionEntity],
    stored: Vec<ProjectIdentityRow>,
) -> Vec<ProjectIdentityRow> {
    let mut candidates: Vec<ProjectIdentityRow> = entities
        .iter()
        .filter(|e| e.kind == EntityKind::ProjectIdentity)
        .map(|e| ProjectIdentityRow {
            fqn: e.fqn.clone(),
            file_path: e.file_path.clone(),
            signature: e.signature.clone(),
            given_names: e.given_names.clone(),
        })
        .collect();
    candidates.extend(stored);
    candidates
}

/// Pick the primary `ProjectIdentity` for a repository.
///
/// The candidates are ranked by a total order, so the pick never depends on
/// the order the parallel parser emitted them:
///
/// 1. NuGet's `PackageId` marker — a published package wins over a
///    non-package project. Only the NuGet parser emits the marker, so the
///    other build systems are ranked by the next keys alone;
/// 2. the shallowest manifest (cross-repo e2e Test 8 pins this for
///    Maven/Gradle/Cargo/npm);
/// 3. the relative manifest path, then the FQN. Several manifests at the
///    repository root used to tie on depth and the first one parsed won, so
///    the repository's identity flipped between indexing runs.
fn select_primary_identity<'a>(
    project_identities: &'a [ProjectIdentityRow],
    repo_path: &str,
) -> Option<&'a ProjectIdentityRow> {
    project_identities.iter().min_by_key(|e| {
        let p = std::path::Path::new(&e.file_path);
        let rel_path = if p.is_absolute() {
            p.strip_prefix(std::path::Path::new(repo_path)).unwrap_or(p)
        } else {
            p
        };
        (
            !has_package_id_marker(&e.signature),
            rel_path.components().count(),
            rel_path.to_path_buf(),
            e.fqn.as_str(),
        )
    })
}

/// Marker string emitted by the MSBuild parser when a project's identity
/// came from an explicit `<PackageId>` (see `msbuild.rs:PACKAGE_ID_MARKER`).
pub(crate) const PACKAGE_ID_MARKER: &str = "identity: package_id";

fn has_package_id_marker(signature: &Option<String>) -> bool {
    signature
        .as_deref()
        .is_some_and(|s| s.contains(PACKAGE_ID_MARKER))
}

pub(crate) fn parse_build_system_from_fqn(fqn: &str) -> &str {
    if fqn.starts_with("maven:") {
        "maven"
    } else if fqn.starts_with("gradle:") {
        "gradle"
    } else if fqn.starts_with("cargo:") {
        "cargo"
    } else if fqn.starts_with("npm:") {
        "npm"
    } else if fqn.starts_with("nuget:") {
        "nuget"
    } else {
        "unknown"
    }
}

pub(crate) fn parse_artifact_identity<'a>(fqn: &'a str, build_system: &str) -> (&'a str, &'a str) {
    let prefix = format!("{}:", build_system);
    let rest = fqn.strip_prefix(&prefix).unwrap_or(fqn);

    match build_system {
        "maven" | "gradle" => {
            let mut parts = rest.splitn(2, ':');
            (
                parts.next().unwrap_or("unknown"),
                parts.next().unwrap_or(rest),
            )
        }
        "cargo" | "nuget" => ("", rest),
        "npm" => parse_npm_scoped_name(rest),
        _ => ("", rest),
    }
}

fn parse_npm_scoped_name(name: &str) -> (&str, &str) {
    if name.starts_with('@') {
        let mut parts = name.splitn(2, '/');
        (
            parts.next().unwrap_or("unknown"),
            parts.next().unwrap_or(name),
        )
    } else {
        ("", name)
    }
}

pub(crate) fn parse_version_from_signature(signature: &Option<String>) -> &str {
    signature
        .as_deref()
        .and_then(|s| {
            s.strip_prefix("version: ")
                .and_then(|v| v.split(',').next())
        })
        .unwrap_or("unknown")
}

/// The `(build system, group, artifact)` identities a declared dependency may
/// resolve to, in the order to try them. The language of the manifest says how
/// its parser wrote the name; guessing it from the name read a Maven group
/// without a dot as a Gradle configuration or a crate (issue #186).
pub(crate) fn dependency_lookup_probes(
    dependency: &BuildDependencyRow,
) -> Vec<(&'static str, &str, &str)> {
    let name = dependency.name.as_str();
    match dependency.language.as_str() {
        // `group:artifact:version`, published by either build system.
        "xml" => jvm_probes(name),
        // `configuration:group:artifact:version`.
        "gradle" => name
            .split_once(':')
            .map(|(_, coordinates)| jvm_probes(coordinates))
            .unwrap_or_default(),
        "toml" => vec![("cargo", "", first_segment(name))],
        "json" => name
            .strip_prefix("npm:")
            .map(|package| {
                let (scope, package) = parse_npm_scoped_name(first_segment(package));
                vec![("npm", scope, package)]
            })
            .unwrap_or_default(),
        "csproj" => name
            .strip_prefix("nuget:")
            .map(|package| vec![("nuget", "", first_segment(package))])
            .unwrap_or_default(),
        // No repository is identified by its Helm chart.
        _ => Vec::new(),
    }
}

/// What precedes the first `:` of `text`: a package name without its version.
fn first_segment(text: &str) -> &str {
    text.split(':').next().unwrap_or(text)
}

/// The probes of the Maven coordinates `group:artifact[:version]`.
fn jvm_probes(coordinates: &str) -> Vec<(&'static str, &str, &str)> {
    let mut segments = coordinates.split(':');
    match (segments.next(), segments.next()) {
        (Some(group_id), Some(artifact_id)) => ["maven", "gradle"]
            .map(|build_system| (build_system, group_id, artifact_id))
            .to_vec(),
        _ => Vec::new(),
    }
}

/// The FQNs of the identities a declared dependency may resolve to, in the
/// order of [`dependency_lookup_probes`].
fn named_artifacts(dependency: &BuildDependencyRow) -> Vec<String> {
    dependency_lookup_probes(dependency)
        .into_iter()
        .map(|(build_system, group_id, artifact_id)| {
            artifact_fqn(build_system, group_id, artifact_id)
        })
        .collect()
}

/// The FQN of the identity [`parse_artifact_identity`] reads these from.
fn artifact_fqn(build_system: &str, group_id: &str, artifact_id: &str) -> String {
    let separator = match (group_id, build_system) {
        ("", _) => "",
        (_, "npm") => "/",
        _ => ":",
    };
    format!("{build_system}:{group_id}{separator}{artifact_id}")
}

/// The artifacts that other repositories may depend on a repository for: the
/// one it is `known_as`, and those of the modules its `identities` tell that
/// are no fixture nor example. By the FQNs of their identities.
fn published_artifacts(
    known_as: Option<String>,
    identities: &[ProjectIdentityRow],
) -> BTreeSet<String> {
    let modules = identities
        .iter()
        .filter(|identity| !is_unpublished(&identity.file_path))
        .map(|identity| identity.fqn.clone());
    known_as.into_iter().chain(modules).collect()
}

/// The repositories building what the `dependencies` name.
async fn find_builders<'a>(
    dependencies: impl IntoIterator<Item = &'a BuildDependencyRow>,
    graph_db: &GraphDb,
) -> Result<Builders> {
    let named: BTreeSet<String> = dependencies.into_iter().flat_map(named_artifacts).collect();
    let named: Vec<String> = named.into_iter().collect();
    let identities = graph_db.find_repository_identities().await?;
    Ok(Builders::of(
        identities,
        graph_db.find_built_artifacts(&named).await?,
    ))
}

/// The most selective substring of a declared dependency name under which a
/// repository with this identity could appear. `None` when the identity is
/// too weak to sweep safely (empty/`unknown` artifact or maven group).
///
/// This must mirror the name formats the parsers emit:
/// - maven/gradle: `group:artifact:version` (optionally `config:` prefixed);
/// - cargo: `dep:version`;
/// - npm: `npm:dep:version` / `npm:@scope/dep:version`;
/// - nuget: `nuget:Name:version`.
///
/// Helm names are deliberately excluded — the forward matcher cannot resolve
/// them (see docs/agent-skills/deps.md limitations).
pub(crate) fn reverse_sweep_needle(
    build_system: &str,
    group_id: &str,
    artifact_id: &str,
) -> Option<String> {
    let usable = |v: &str| !v.is_empty() && v != "unknown";
    if !usable(artifact_id) {
        return None;
    }
    match build_system {
        "maven" | "gradle" => {
            if usable(group_id) {
                Some(format!("{group_id}:{artifact_id}"))
            } else {
                None
            }
        }
        "cargo" => Some(format!("{artifact_id}:")),
        "npm" => {
            if group_id.starts_with('@') {
                // Scoped identity: group_id holds the scope ("@acme"),
                // artifact_id the package ("ui-kit"); consumers declare
                // `npm:@acme/ui-kit:<range>`.
                Some(format!("npm:{group_id}/{artifact_id}:"))
            } else {
                Some(format!("npm:{artifact_id}:"))
            }
        }
        "nuget" => Some(format!("nuget:{artifact_id}:")),
        _ => None,
    }
}

/// Resolve the build dependencies `repo_name` declares against the registry of
/// indexed repositories.
///
/// For each name (in input order — never re-sorted, callers rely on the
/// query's ORDER BY for stable output), returns the declared name verbatim
/// together with the repository it resolves to, or `None` when no indexed
/// repository matches. Those on a module of `repo_name` itself are left out:
/// they are on no other repository, indexed or not. Resolution delegates
/// entirely to [`Builders::repository_of`], shared with ingest linking — there
/// is no second copy of the matching rules.
pub(crate) async fn resolve_declared_dependencies(
    repo_name: &str,
    dependencies: &[BuildDependencyRow],
    graph_db: &GraphDb,
) -> Result<Vec<(String, Option<String>)>> {
    let builders = find_builders(dependencies, graph_db).await?;
    Ok(dependencies
        .iter()
        .map(|dependency| (dependency, builders.repository_of(repo_name, dependency)))
        .filter(|(_, on)| *on != Some(repo_name))
        .map(|(dependency, on)| (dependency.name.clone(), on.map(str::to_string)))
        .collect())
}

/// What `repo_name` itself declares: not what only its fixtures do
/// ([`is_of_fixtures`]).
pub(crate) async fn find_own_dependencies(
    repo_name: &str,
    graph_db: &GraphDb,
) -> Result<Vec<BuildDependencyRow>> {
    let mut declared = graph_db.find_build_dependencies(repo_name).await?;
    let manifests = graph_db.find_manifests(&[repo_name.to_string()]).await?;
    let with_own = with_own_manifest(manifests);
    declared.retain(|dependency| !is_of_fixtures(repo_name, dependency, &with_own));
    Ok(declared)
}

/// What the other repositories declare that names one of the `artifacts`
/// `repo_name` builds, each after the repository declaring it. Another one may
/// build it too: [`Builders::repository_of`] tells which it is on.
///
/// `None` when none of them can be named ([`reverse_sweep_needle`]).
async fn find_declaring(
    repo_name: &str,
    artifacts: &BTreeSet<String>,
    graph_db: &GraphDb,
) -> Result<Option<Vec<(String, BuildDependencyRow)>>> {
    let needles: BTreeSet<String> = artifacts
        .iter()
        .filter_map(|fqn| {
            let build_system = parse_build_system_from_fqn(fqn);
            let (group_id, artifact_id) = parse_artifact_identity(fqn, build_system);
            reverse_sweep_needle(build_system, group_id, artifact_id)
        })
        .collect();
    if needles.is_empty() {
        return Ok(None);
    }
    let needles: Vec<String> = needles.into_iter().collect();
    let mut declaring = graph_db
        .find_dependency_candidates(&needles, repo_name)
        .await?;
    declaring.retain(|(_, dependency)| {
        let named = named_artifacts(dependency);
        named.iter().any(|fqn| artifacts.contains(fqn))
    });
    Ok(Some(declaring))
}

/// Indexed repositories that depend on `repo_name`, known as `identity`, or on
/// a module of it, mapped to the first declared name that resolves to it. One
/// whose fixtures alone do is none of them ([`is_of_fixtures`]).
///
/// `Ok(None)` means the question is **unanswerable**: neither this repository
/// nor a module of it has a matchable build identity (`reverse_sweep_needle`
/// returned `None` for each — e.g. `build_system: "none"`, or a Maven identity
/// without a group). This is deliberately distinct from `Ok(Some(empty))`,
/// which means every indexed repository's declarations were checked and none
/// resolves to it: `cli_tools::deps` must never render that for `None`.
pub(crate) async fn find_declaring_consumers(
    repo_name: &str,
    identity: &RepoIdentity,
    graph_db: &GraphDb,
) -> Result<Option<BTreeMap<String, String>>> {
    let known_as = artifact_fqn(
        &identity.build_system,
        &identity.group_id,
        &identity.artifact_id,
    );
    let identities = graph_db.find_project_identities(repo_name).await?;
    let artifacts = published_artifacts(Some(known_as), &identities);
    let Some(declaring) = find_declaring(repo_name, &artifacts, graph_db).await? else {
        return Ok(None);
    };

    let builders = find_builders(declaring.iter().map(|(_, named)| named), graph_db).await?;
    let consumers: Vec<String> = declaring.iter().map(|(name, _)| name.clone()).collect();
    let with_own = with_own_manifest(graph_db.find_manifests(&consumers).await?);
    let consumers = told_edges(&declaring, &builders, &with_own)
        .into_iter()
        .filter(|((_, on), told)| *on == repo_name && !told.by_fixtures)
        .map(|((consumer, _), told)| (consumer.to_string(), told.declared_as.to_string()));
    Ok(Some(consumers.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::graph::BuiltArtifact;

    #[test]
    fn test_parse_build_system_maven() {
        assert_eq!(
            parse_build_system_from_fqn("maven:com.example:app"),
            "maven"
        );
    }

    #[test]
    fn test_parse_build_system_cargo() {
        assert_eq!(parse_build_system_from_fqn("cargo:my-crate"), "cargo");
    }

    #[test]
    fn test_parse_build_system_npm() {
        assert_eq!(parse_build_system_from_fqn("npm:@scope/package"), "npm");
    }

    #[test]
    fn test_parse_build_system_gradle() {
        assert_eq!(
            parse_build_system_from_fqn("gradle:com.example:app"),
            "gradle"
        );
    }

    // ---- §11.5 NuGet wiring ----

    #[test]
    fn test_parse_build_system_nuget() {
        assert_eq!(parse_build_system_from_fqn("nuget:codemap-mcp"), "nuget");
    }

    #[test]
    fn test_parse_artifact_identity_nuget_flat() {
        // NuGet IDs are flat (no group), just like Cargo.
        let (gid, aid) = parse_artifact_identity("nuget:Acme.Auth.Lib", "nuget");
        assert_eq!(gid, "");
        assert_eq!(aid, "Acme.Auth.Lib");
    }

    #[test]
    fn test_parse_artifact_identity_nuget_with_version() {
        // Even with a version suffix the identity is the bare name.
        let (gid, aid) = parse_artifact_identity("nuget:Tomlyn:0.17.0", "nuget");
        assert_eq!(gid, "");
        assert_eq!(aid, "Tomlyn:0.17.0");
    }

    #[test]
    fn test_has_package_id_marker() {
        let marked = Some("version: 2.8.1, build_system: nuget, identity: package_id".to_string());
        assert!(has_package_id_marker(&marked));

        let unmarked = Some("version: 1.0.0, build_system: nuget".to_string());
        assert!(!has_package_id_marker(&unmarked));

        assert!(!has_package_id_marker(&None));
    }

    #[test]
    fn test_parse_artifact_identity_maven() {
        let (gid, aid) = parse_artifact_identity("maven:com.example:my-app", "maven");
        assert_eq!(gid, "com.example");
        assert_eq!(aid, "my-app");
    }

    #[test]
    fn test_parse_artifact_identity_cargo() {
        let (gid, aid) = parse_artifact_identity("cargo:my-crate", "cargo");
        assert_eq!(gid, "");
        assert_eq!(aid, "my-crate");
    }

    #[test]
    fn test_parse_artifact_identity_npm_scoped() {
        let (gid, aid) = parse_artifact_identity("npm:@scope/my-pkg", "npm");
        assert_eq!(gid, "@scope");
        assert_eq!(aid, "my-pkg");
    }

    #[test]
    fn test_parse_artifact_identity_npm_unscoped() {
        let (gid, aid) = parse_artifact_identity("npm:my-pkg", "npm");
        assert_eq!(gid, "");
        assert_eq!(aid, "my-pkg");
    }

    #[test]
    fn test_primary_selection_prefers_package_id_marker() {
        // Three NuGet identities at depth 2 — one carries the marker.
        // Marker-aware selection picks the marked one regardless of
        // alphabetical order or depth ties.
        let identities = [
            project_identity(
                "nuget:CodeMap",
                "src/CodeMap.Core/Core.csproj",
                "version: 1.0.0, build_system: nuget",
            ),
            project_identity(
                "nuget:codemap-mcp",
                "src/CodeMap.Daemon/CodeMap.Daemon.csproj",
                "version: 2.8.1, build_system: nuget, identity: package_id",
            ),
        ];
        let primary = select_primary_identity(&identities, "/repo");
        assert_eq!(
            primary.map(|e| e.fqn.as_str()),
            Some("nuget:codemap-mcp"),
            "marker must win over depth-tied unmarked candidates"
        );
    }

    #[test]
    fn test_primary_selection_falls_back_to_shallowest_without_marker() {
        // No marker → falls back to shallowest-path rule (the existing
        // min_by_key behavior cross-repo e2e Test 8 pins for
        // Maven/Gradle/Cargo/npm).
        let identities = [
            project_identity(
                "nuget:nested-app",
                "src/Nested/Nested.csproj",
                "version: 1.0.0, build_system: nuget",
            ),
            project_identity(
                "nuget:root-app",
                "App.csproj",
                "version: 1.0.0, build_system: nuget",
            ),
        ];
        let primary = select_primary_identity(&identities, "/repo");
        assert_eq!(
            primary.map(|e| e.fqn.as_str()),
            Some("nuget:root-app"),
            "shallowest wins when no marker is present"
        );
    }

    fn project_identity(fqn: &str, file_path: &str, signature: &str) -> ProjectIdentityRow {
        ProjectIdentityRow {
            fqn: fqn.to_string(),
            file_path: file_path.to_string(),
            signature: Some(signature.to_string()),
            given_names: Vec::new(),
        }
    }

    /// Issue #135: an incremental run re-parsing a module's `pom.xml` alone
    /// ranks it with the root `pom.xml` the graph holds, and the root stays
    /// the identity, as on a full run.
    #[test]
    fn test_primary_selection_ranks_the_batch_with_the_stored_manifests() {
        use crate::models::{EntityKind, ResolutionEntity};

        let core = ResolutionEntity {
            uuid: uuid::Uuid::new_v4(),
            name: "qa-ident-core".to_string(),
            fqn: "maven:qa.ident:qa-ident-core".to_string(),
            file_path: "/repo/core/pom.xml".to_string(),
            start_line: 1,
            end_line: 1,
            scope_lines: None,
            kind: EntityKind::ProjectIdentity,
            enclosing_class: None,
            enclosing_class_fqn: None,
            object_types: Default::default(),
            signature: Some("version: 1.0.1, build_system: maven".to_string()),
            reference_intents: vec![],
            relationships: vec![],
            alias_module_path: None,
            original_export_name: None,
            default_export: None,
            given_names: Vec::new(),
            value_types: Vec::new(),
            is_test_context: false,
            internal_linkage: false,
            included_sources: Vec::new(),
            rust_file: Default::default(),
            import_scope: None,
        };
        let not_an_identity = ResolutionEntity {
            kind: EntityKind::BuildDependency,
            fqn: "maven:qa.ident:qa-ident-other".to_string(),
            file_path: "pom.xml".to_string(),
            ..core.clone()
        };
        let stored = vec![
            project_identity(
                "maven:qa.ident:qa-ident-root",
                "pom.xml",
                "version: 1.0.0, build_system: maven",
            ),
            project_identity(
                "maven:qa.ident:qa-ident-core",
                "core/pom.xml",
                "version: 1.0.1, build_system: maven",
            ),
        ];
        let candidates = identity_candidates(&[core.clone(), not_an_identity.clone()], stored);
        assert_eq!(candidates.len(), 3);
        assert_eq!(
            select_primary_identity(&candidates, "/repo").map(|e| e.fqn.as_str()),
            Some("maven:qa.ident:qa-ident-root")
        );
        // Without the stored manifests, the batch's module alone is picked:
        // what an incremental run did before.
        let batch_only = identity_candidates(&[core, not_an_identity], Vec::new());
        assert_eq!(
            select_primary_identity(&batch_only, "/repo").map(|e| e.fqn.as_str()),
            Some("maven:qa.ident:qa-ident-core")
        );
    }

    /// Every permutation of `identities` must select the same FQN.
    fn assert_order_independent(identities: &[ProjectIdentityRow], expected: &str) {
        let refs: Vec<&ProjectIdentityRow> = identities.iter().collect();
        let n = refs.len();
        // Heap's algorithm over the indices.
        let mut order: Vec<usize> = (0..n).collect();
        let mut counters = vec![0; n];
        let check = |order: &[usize]| {
            let permuted: Vec<ProjectIdentityRow> =
                order.iter().map(|&i| refs[i].clone()).collect();
            assert_eq!(
                select_primary_identity(&permuted, "/repo").map(|e| e.fqn.as_str()),
                Some(expected),
                "input order {:?}",
                permuted.iter().map(|e| e.fqn.as_str()).collect::<Vec<_>>()
            );
        };
        check(&order);
        let mut i = 0;
        while i < n {
            if counters[i] < i {
                let swap = if i % 2 == 0 { 0 } else { counters[i] };
                order.swap(swap, i);
                check(&order);
                counters[i] += 1;
                i = 0;
            } else {
                counters[i] = 0;
                i += 1;
            }
        }
    }

    /// Several manifests at the repository root (the build_systems fixture:
    /// `App.csproj`, `Cargo.toml`, `ClassLib.csproj`, `build.gradle`,
    /// `pom.xml`) tie on depth. The pick used to depend on the order the
    /// parallel parser emitted them, so the repository's identity flipped
    /// between runs. Ties now break on the relative manifest path.
    #[test]
    fn test_primary_selection_is_independent_of_input_order() {
        let root_manifests = [
            project_identity(
                "nuget:App",
                "/repo/App.csproj",
                "version: 1.0.0, build_system: nuget",
            ),
            project_identity(
                "cargo:fixture",
                "/repo/Cargo.toml",
                "version: 0.1.0, build_system: cargo",
            ),
            project_identity(
                "nuget:ClassLib",
                "/repo/ClassLib.csproj",
                "version: 1.0.0, build_system: nuget",
            ),
            project_identity(
                "gradle:com.x:app",
                "/repo/build.gradle",
                "version: 1.0, build_system: gradle",
            ),
            project_identity(
                "maven:com.x:app",
                "/repo/pom.xml",
                "version: 1.0, build_system: maven",
            ),
        ];
        assert_order_independent(&root_manifests, "nuget:App");
    }

    /// Several `<PackageId>`-marked projects: still deterministic, the
    /// shallowest marked one wins, then the path.
    #[test]
    fn test_primary_selection_among_marked_identities_is_deterministic() {
        let marked = "version: 1.0.0, build_system: nuget, identity: package_id";
        let identities = [
            project_identity("nuget:Deep", "src/a/b/Deep.csproj", marked),
            project_identity("nuget:Zeta", "src/Zeta/Zeta.csproj", marked),
            project_identity("nuget:Alpha", "src/Alpha/Alpha.csproj", marked),
            project_identity(
                "cargo:root",
                "Cargo.toml",
                "version: 0.1.0, build_system: cargo",
            ),
        ];
        assert_order_independent(&identities, "nuget:Alpha");
    }

    #[test]
    fn test_parse_version_from_signature() {
        assert_eq!(
            parse_version_from_signature(&Some("version: 1.0.0, build_system: maven".to_string())),
            "1.0.0"
        );
    }

    #[test]
    fn test_parse_version_from_signature_nuget_with_marker() {
        // The marker is inert for version extraction — only the `version: `
        // prefix is read.
        assert_eq!(
            parse_version_from_signature(&Some(
                "version: 2.8.1, build_system: nuget, identity: package_id".to_string()
            )),
            "2.8.1"
        );
    }

    #[test]
    fn test_parse_version_from_signature_none() {
        assert_eq!(parse_version_from_signature(&None), "unknown");
    }

    // ─── Dependency matching logic (not just parsing) ─────────────────────

    /// Pins the string form of `EntityKind::BuildDependency` used as a Cypher
    /// literal in `find_build_dependencies` /
    /// `find_dependency_candidates` (`src/db/graph/query_repo.rs`) — if the
    /// `EntityKind` string table ever drifts, those queries would silently
    /// return nothing. So would `find_manifests`, which reads both.
    #[test]
    fn test_build_dependency_kind_string_matches_cypher_literal() {
        assert_eq!(EntityKind::BuildDependency.to_string(), "build_dependency");
        assert_eq!(EntityKind::ProjectIdentity.to_string(), "project_identity");
    }

    fn probes(language: &str, name: &str) -> Vec<(&'static str, String, String)> {
        let dependency = BuildDependencyRow {
            name: name.to_string(),
            language: language.to_string(),
            manifests: Vec::new(),
        };
        dependency_lookup_probes(&dependency)
            .into_iter()
            .map(|(build_system, group, artifact)| {
                (build_system, group.to_string(), artifact.to_string())
            })
            .collect()
    }

    /// Each manifest's names are read as its own parser writes them: no
    /// dependency probes another ecosystem's identities, whatever its name
    /// looks like (issue #186).
    #[test]
    fn test_probes_follow_the_manifest_language() {
        let probe = |build_system: &'static str, group: &str, artifact: &str| {
            (build_system, group.to_string(), artifact.to_string())
        };
        let jvm = |group: &str, artifact: &str| {
            vec![
                probe("maven", group, artifact),
                probe("gradle", group, artifact),
            ]
        };
        for (language, name, expected) in [
            (
                "xml",
                "org.springframework:spring-core:5.3.29",
                jvm("org.springframework", "spring-core"),
            ),
            // A groupId without a dot is a groupId, not a Gradle
            // configuration nor a crate.
            (
                "xml",
                "qarpacme:qa-rp-core-lib:1.0",
                jvm("qarpacme", "qa-rp-core-lib"),
            ),
            (
                "gradle",
                "implementation:org.example:real-dep:1.0.0",
                jvm("org.example", "real-dep"),
            ),
            ("gradle", "api:junit:junit", jvm("junit", "junit")),
            ("toml", "serde:1.0", vec![probe("cargo", "", "serde")]),
            // The version range may contain a ':'.
            (
                "json",
                "npm:@acme/ui-kit:workspace:*",
                vec![probe("npm", "@acme", "ui-kit")],
            ),
            (
                "json",
                "npm:react-hook-form:^7.84.0",
                vec![probe("npm", "", "react-hook-form")],
            ),
            (
                "csproj",
                "nuget:Acme.Auth.Lib:1.0.0",
                vec![probe("nuget", "", "Acme.Auth.Lib")],
            ),
            // A chart named like a crate is not that crate.
            ("helm", "postgresql", vec![]),
        ] {
            assert_eq!(probes(language, name), expected, "{language} {name}");
        }
    }

    /// Round-trip: what the primary-identity writer stored via
    /// `parse_artifact_identity` must be found by the matcher's probes for a
    /// dependency declared with the parser's name format.
    #[test]
    fn test_probe_matches_stored_identity_round_trip() {
        for (identity, build_system, language, declared) in [
            ("npm:@acme/ui-kit", "npm", "json", "npm:@acme/ui-kit:^1.0.0"),
            (
                "npm:chrome-devtools-mcp",
                "npm",
                "json",
                "npm:chrome-devtools-mcp:^1.9.0",
            ),
            ("cargo:cdp-lite", "cargo", "toml", "cdp-lite:0.2"),
            (
                "nuget:Acme.Auth.Lib",
                "nuget",
                "csproj",
                "nuget:Acme.Auth.Lib:1.0.0",
            ),
            (
                "maven:com.zaxxer:HikariCP",
                "maven",
                "xml",
                "com.zaxxer:HikariCP:5.1.0",
            ),
            (
                "maven:com.zaxxer:HikariCP",
                "maven",
                "gradle",
                "implementation:com.zaxxer:HikariCP:5.1.0",
            ),
        ] {
            let (group, artifact) = parse_artifact_identity(identity, build_system);
            assert!(
                probes(language, declared).iter().any(|(b, g, a)| {
                    (*b, g.as_str(), a.as_str()) == (build_system, group, artifact)
                }),
                "{declared} must probe {identity}"
            );
        }
    }

    // ─── Every artifact a repository builds (issue #296) ───────────────────

    #[test]
    fn the_fqn_of_an_artifact_is_that_of_its_identity() {
        for fqn in [
            "maven:qa.lib:lib-api",
            "gradle:qa.lib:core",
            "npm:@qa/kit",
            "npm:kit",
            "cargo:qa-net",
            "nuget:Acme.Net",
        ] {
            let build_system = parse_build_system_from_fqn(fqn);
            let (group_id, artifact_id) = parse_artifact_identity(fqn, build_system);
            assert_eq!(artifact_fqn(build_system, group_id, artifact_id), fqn);
        }
    }

    /// Others may depend on the modules of a repository, not on its fixtures.
    /// The one it is known by counts wherever its manifest is.
    #[test]
    fn a_repository_publishes_its_modules() {
        let maven = "version: 1.0, build_system: maven";
        let identities = [
            project_identity("maven:qa:sample", "samples/pom.xml", maven),
            project_identity("maven:qa:it", "api/src/test/pom.xml", maven),
            project_identity("maven:qa:api", "libs/api/pom.xml", maven),
        ];
        let published = |known_as: Option<&str>| {
            let known_as = known_as.map(str::to_string);
            Vec::from_iter(published_artifacts(known_as, &identities))
        };
        assert_eq!(published(None), ["maven:qa:api"]);
        assert_eq!(
            published(Some("maven:qa:sample")),
            ["maven:qa:api", "maven:qa:sample"]
        );
    }

    /// A run moves the edge of a consumer to another repository building what
    /// it depends on, and leaves alone the edges it cannot tell of.
    #[test]
    fn a_run_changes_the_edges_into_those_that_build_the_same() {
        let artifact = |repo_name: &str| BuiltArtifact {
            repo_name: repo_name.to_string(),
            fqn: "maven:qa:api".to_string(),
            file_path: "api/pom.xml".to_string(),
            is_private: false,
        };
        let builders = Builders::of([], [artifact("lib"), artifact("fork")]);
        let declared = ["qa:api:1.0", "qa:api:2.0", "qa:none:1.0"].map(|name| {
            let dependency = BuildDependencyRow {
                name: name.to_string(),
                language: "xml".to_string(),
                manifests: vec!["pom.xml".to_string()],
            };
            ("app".to_string(), dependency)
        });
        let told = told_edges(&declared, &builders, &BTreeSet::new());
        let api_1 = Told {
            by_fixtures: false,
            declared_as: "qa:api:1.0",
        };
        assert_eq!(told, BTreeMap::from([(("app", "fork"), api_1)]));

        let api = BTreeSet::from(["maven:qa:api".to_string()]);
        let stale = [("app", "lib"), ("app", "other")];
        let changed = |repo_name: &str, artifacts: &BTreeSet<String>| {
            changeable(repo_name, artifacts, &builders, stale.into_iter())
        };
        assert_eq!(changed("fork", &api), [("app", "lib")]);
        assert_eq!(changed("app", &BTreeSet::new()), stale);
        assert_eq!(changed("other", &BTreeSet::new()), [("app", "other")]);
        assert_eq!(changed("unrelated", &BTreeSet::new()), []);
    }

    // ─── What only fixtures and examples declare (issue #311) ──────────────

    /// The root manifest of `shop` declares nothing, that of `app` what its
    /// fixture does, and `demos` holds an example alone. The fixture of `site`
    /// and the package itself depend on two packages of one repository.
    #[test]
    fn a_dependency_of_fixtures_alone_is_told_apart() {
        const FIXTURE: &str = "test/fixtures/sample/package.json";
        const EXAMPLE: &str = "Examples/basic/package.json";
        let built = ["lodash", "aa-lodash-fp"].map(|name| BuiltArtifact {
            repo_name: "lodash".to_string(),
            fqn: format!("npm:{name}"),
            file_path: format!("packages/{name}/package.json"),
            is_private: false,
        });
        let builders = Builders::of([], built);
        let declared = [
            ("shop", "npm:lodash:^4", vec![FIXTURE]),
            ("app", "npm:lodash:^4", vec![FIXTURE, "package.json"]),
            ("demos", "npm:lodash:^4", vec![EXAMPLE]),
            ("site", "npm:aa-lodash-fp:^4", vec![FIXTURE]),
            ("site", "npm:lodash:^4", vec!["packages/site/package.json"]),
        ];
        let manifests = declared
            .iter()
            .flat_map(|(repo, _, manifests)| manifests.iter().map(move |file| (*repo, *file)))
            .chain([("shop", "package.json"), ("demos", FIXTURE)])
            .map(|(repo, file)| (repo.to_string(), file.to_string()));
        let with_own = with_own_manifest(manifests.collect());
        let declared = declared.map(|(consumer, name, manifests)| {
            let dependency = BuildDependencyRow {
                name: name.to_string(),
                language: "json".to_string(),
                manifests: manifests.into_iter().map(str::to_string).collect(),
            };
            (consumer.to_string(), dependency)
        });
        let expected = [
            ("app", false),
            ("demos", false),
            ("shop", true),
            ("site", false),
        ]
        .map(|(consumer, by_fixtures)| {
            let told = Told {
                by_fixtures,
                declared_as: "npm:lodash:^4",
            };
            ((consumer, "lodash"), told)
        });
        let told = told_edges(&declared, &builders, &with_own);
        assert_eq!(told, BTreeMap::from(expected));
    }

    /// The edge from `shop` to `lodash` is one of its fixtures, and it has none
    /// to `react`. A run of either side gives it the type it has, once, and one
    /// of another repository leaves it as it is, unless there is none.
    #[test]
    fn an_edge_takes_the_type_that_is_told() {
        let told = Told {
            by_fixtures: true,
            declared_as: "npm:lodash:^4",
        };
        let edge = |on: &str, by_fixtures: bool| RepoDependency {
            consumer: "shop".to_string(),
            on: on.to_string(),
            by_fixtures,
        };
        let (own, of_fixtures) = (edge("lodash", false), edge("lodash", true));
        let linked = Some((("shop", "lodash"), Some(told)));
        let removed = Some((("shop", "react"), None));
        for (run_of, stored, expected) in [
            ("shop", vec![own.clone()], linked),
            ("lodash", vec![own.clone()], linked),
            ("app", vec![own.clone()], None),
            ("app", vec![], linked),
            ("lodash", vec![of_fixtures.clone()], None),
            ("lodash", vec![own, of_fixtures.clone()], linked),
            (
                "shop",
                vec![of_fixtures.clone(), edge("react", true)],
                removed,
            ),
            ("app", vec![of_fixtures, edge("react", true)], None),
        ] {
            let told = BTreeMap::from([(("shop", "lodash"), told)]);
            let no_artifact = BTreeSet::new();
            let changed = changes(run_of, &no_artifact, &Builders::default(), &told, &stored);
            let expected: BTreeMap<_, _> = expected.into_iter().collect();
            assert_eq!(changed, expected, "a run of {run_of} on {stored:?}");
        }
    }

    // ─── Reverse sweep needles ─────────────────────────────────────────────

    #[test]
    fn test_reverse_sweep_needle_npm_scoped() {
        let needle = reverse_sweep_needle("npm", "@acme", "ui-kit");
        assert_eq!(needle.as_deref(), Some("npm:@acme/ui-kit:"));
    }

    #[test]
    fn test_reverse_sweep_needle_npm_unscoped() {
        let needle = reverse_sweep_needle("npm", "", "job-watch-ui");
        assert_eq!(needle.as_deref(), Some("npm:job-watch-ui:"));
    }

    #[test]
    fn test_reverse_sweep_needle_maven_gradle() {
        assert_eq!(
            reverse_sweep_needle("maven", "com.acme", "auth-lib").as_deref(),
            Some("com.acme:auth-lib")
        );
        assert_eq!(
            reverse_sweep_needle("gradle", "com.acme", "auth-lib").as_deref(),
            Some("com.acme:auth-lib")
        );
    }

    #[test]
    fn test_reverse_sweep_needle_cargo_nuget() {
        assert_eq!(
            reverse_sweep_needle("cargo", "", "cdp-lite").as_deref(),
            Some("cdp-lite:")
        );
        assert_eq!(
            reverse_sweep_needle("nuget", "", "Acme.Auth.Lib").as_deref(),
            Some("nuget:Acme.Auth.Lib:")
        );
    }

    #[test]
    fn test_reverse_sweep_needle_none_for_weak_identity() {
        assert_eq!(reverse_sweep_needle("npm", "", ""), None);
        assert_eq!(reverse_sweep_needle("npm", "", "unknown"), None);
        assert_eq!(reverse_sweep_needle("maven", "", "auth-lib"), None);
        assert_eq!(reverse_sweep_needle("maven", "unknown", "auth-lib"), None);
        assert_eq!(reverse_sweep_needle("none", "", "job-watch-ui"), None);
        assert_eq!(reverse_sweep_needle("helm", "", "postgresql"), None);
    }

    /// Closure test: for every supported identity, the needle must actually
    /// appear inside the dependency name a consumer would declare in that
    /// build system's parser format. This is the invariant the reverse sweep
    /// silently depends on; any parser that changes its name format must
    /// update this table.
    #[test]
    fn test_reverse_sweep_needle_is_substring_of_declared_names() {
        let cases: &[(&str, &str, &str, &[&str])] = &[
            (
                "npm",
                "@acme",
                "ui-kit",
                &["npm:@acme/ui-kit:^1.0.0", "npm:@acme/ui-kit:workspace:*"],
            ),
            ("npm", "", "job-watch-ui", &["npm:job-watch-ui:^0.4.5"]),
            (
                "cargo",
                "",
                "cdp-lite",
                &["cdp-lite:0.2", "cdp-lite:unknown"],
            ),
            (
                "maven",
                "com.acme",
                "auth-lib",
                &[
                    "com.acme:auth-lib:1.0.0",
                    "implementation:com.acme:auth-lib:1.0.0",
                ],
            ),
            (
                "gradle",
                "com.acme",
                "auth-lib",
                &[
                    "com.acme:auth-lib:1.0.0",
                    "implementation:com.acme:auth-lib:1.0.0",
                ],
            ),
            ("nuget", "", "Acme.Auth.Lib", &["nuget:Acme.Auth.Lib:1.0.0"]),
        ];

        for (build_system, group_id, artifact_id, declared_names) in cases {
            let needle =
                reverse_sweep_needle(build_system, group_id, artifact_id).unwrap_or_else(|| {
                    panic!("needle must exist for {build_system}:{group_id}:{artifact_id}")
                });
            for name in declared_names.iter() {
                assert!(
                    name.contains(&needle),
                    "needle '{needle}' must be a substring of declared name '{name}' \
                     (identity {build_system}:{group_id}:{artifact_id})"
                );
            }
        }
    }
}
