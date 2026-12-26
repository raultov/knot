use std::collections::BTreeMap;

use anyhow::Result;
use tracing::info;

use crate::config::Config;
use crate::db::graph::{
    BuildDependencyRow, DeleteExt, GraphDb, ProjectIdentityRow, RepoIdentity, RepoQueryExt,
    UpsertExt,
};
use crate::models::{EntityKind, ResolutionEntity};

pub async fn link_cross_repo_dependencies(
    entities: &[ResolutionEntity],
    graph_db: &GraphDb,
    cfg: &Config,
) -> Result<()> {
    let project_identities = identity_candidates(
        entities,
        graph_db.find_project_identities(&cfg.repo_name).await?,
    );

    let identity = match select_primary_identity(&project_identities, &cfg.repo_path) {
        Some(primary) => {
            let build_system = parse_build_system_from_fqn(&primary.fqn).to_string();
            let (group_id, artifact_id) = parse_artifact_identity(&primary.fqn, &build_system);
            let version = parse_version_from_signature(&primary.signature).to_string();

            graph_db
                .upsert_repository(
                    &cfg.repo_name,
                    &build_system,
                    group_id,
                    artifact_id,
                    &version,
                )
                .await?;

            Some(RepoIdentity {
                build_system,
                group_id: group_id.to_string(),
                artifact_id: artifact_id.to_string(),
                version,
            })
        }
        None => {
            // No manifest declares an identity, in the batch or in the graph,
            // which holds those of every unchanged file: one stored on the
            // node comes from a manifest since deleted or gitignored (issue
            // #185).
            graph_db.upsert_repository_node(&cfg.repo_name).await?;
            None
        }
    };

    // Everything persisted for the repo: the batch, ingested before this
    // runs, and the unchanged manifests. The latter are what makes
    // re-indexing a consumer create edges to a library indexed afterwards.
    let dependencies = graph_db.find_build_dependencies(&cfg.repo_name).await?;

    let mut linked: Vec<String> = Vec::new();
    for dependency in &dependencies {
        if let Some(matched_repo) = match_dependency_to_repository(dependency, graph_db).await?
            && matched_repo != cfg.repo_name
        {
            graph_db
                .upsert_repo_dependency(&cfg.repo_name, &matched_repo)
                .await?;
            info!(
                "Cross-repo link: '{}' -> '{}' (via build dependency: {})",
                cfg.repo_name, matched_repo, dependency.name
            );
            linked.push(matched_repo);
        }
    }

    // The declarations above are this repository's complete set, so an edge
    // they no longer produce belongs to a dependency removed from its
    // manifests (issue #68). The reverse sweep of a library only adds edges
    // these same declarations resolve to.
    for removed in graph_db
        .delete_stale_repo_dependencies(&cfg.repo_name, &linked)
        .await?
    {
        info!(
            "Cross-repo link removed: '{}' -> '{}' (no longer declared)",
            cfg.repo_name, removed
        );
    }

    // Reverse sweep: indexing the *library* side creates DEPENDS_ON edges
    // from already-indexed consumers without re-indexing them, and deletes
    // those of consumers that no longer resolve to its identity. Net
    // contract: re-indexing either side of the relationship updates the edge.
    sweep_existing_consumers(&cfg.repo_name, identity.as_ref(), graph_db).await?;

    Ok(())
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

async fn match_dependency_to_repository(
    dependency: &BuildDependencyRow,
    graph_db: &GraphDb,
) -> Result<Option<String>> {
    for (build_system, group_id, artifact_id) in dependency_lookup_probes(dependency) {
        if let Some(repo) = graph_db
            .find_repository_by_artifact(group_id, artifact_id, build_system)
            .await?
        {
            return Ok(Some(repo));
        }
    }
    Ok(None)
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

/// Resolve declared build-dependency names against the repository registry.
///
/// For each name (in input order — never re-sorted, callers rely on the
/// query's ORDER BY for stable output), returns the declared name verbatim
/// together with the repository it resolves to, or `None` when no indexed
/// repository matches. Resolution delegates entirely to
/// [`match_dependency_to_repository`], so the probe precedence is shared
/// with ingest linking — there is no second copy of the matching rules.
pub(crate) async fn resolve_declared_dependencies(
    dependencies: &[BuildDependencyRow],
    graph_db: &GraphDb,
) -> Result<Vec<(String, Option<String>)>> {
    let mut resolved = Vec::with_capacity(dependencies.len());
    for dependency in dependencies {
        let repo = match_dependency_to_repository(dependency, graph_db).await?;
        resolved.push((dependency.name.clone(), repo));
    }
    Ok(resolved)
}

/// Indexed repositories that declare `repo_name` as a build dependency,
/// mapped to the first declared name that resolves back to it.
///
/// `Ok(None)` means the question is **unanswerable**: this repository has no
/// matchable build identity (`reverse_sweep_needle` returned `None` — e.g.
/// `build_system: "none"`, or a Maven identity without a group). This is
/// deliberately distinct from `Ok(Some(empty))`, which means every indexed
/// repository's declarations were checked and none resolves to it. Callers
/// (the reverse sweep at ingest, and the reverse diagnostics in
/// `cli_tools::deps`) must never render "nobody declares it" for `None`.
pub(crate) async fn find_declaring_consumers(
    repo_name: &str,
    identity: &RepoIdentity,
    graph_db: &GraphDb,
) -> Result<Option<BTreeMap<String, String>>> {
    let Some(needle) = reverse_sweep_needle(
        &identity.build_system,
        &identity.group_id,
        &identity.artifact_id,
    ) else {
        return Ok(None);
    };

    let candidates = graph_db
        .find_dependency_candidates(&needle, repo_name)
        .await?;

    let mut consumers: BTreeMap<String, String> = BTreeMap::new();
    for (consumer, dependency) in candidates {
        if consumer == repo_name {
            continue;
        }
        if match_dependency_to_repository(&dependency, graph_db)
            .await?
            .as_deref()
            == Some(repo_name)
            && !consumers.contains_key(&consumer)
        {
            consumers.insert(consumer, dependency.name);
        }
    }
    Ok(Some(consumers))
}

/// Create `DEPENDS_ON` edges from already-indexed consumers to this
/// repository, so a dependency edge appears the moment the library itself is
/// indexed. Precision is delegated entirely to
/// `match_dependency_to_repository`: the Cypher `CONTAINS` filter only
/// narrows candidates (one `NodeIndexContainsScan` on the name text index),
/// and an edge is created only when the authoritative matcher resolves the
/// raw dependency name back to exactly this repository. There is no second
/// copy of the matching rules. An edge the matcher no longer produces, the
/// identity having changed or gone, is deleted (issue #185).
async fn sweep_existing_consumers(
    repo_name: &str,
    identity: Option<&RepoIdentity>,
    graph_db: &GraphDb,
) -> Result<()> {
    // Without a matchable identity, no consumer can declare this repo.
    let consumers: Vec<String> = match identity {
        Some(identity) => find_declaring_consumers(repo_name, identity, graph_db)
            .await?
            .map(|consumers| consumers.into_keys().collect())
            .unwrap_or_default(),
        None => Vec::new(),
    };

    for consumer in &consumers {
        graph_db.upsert_repo_dependency(consumer, repo_name).await?;
        info!("Cross-repo link (reverse sweep): '{consumer}' -> '{repo_name}'");
    }
    for former in graph_db
        .delete_stale_repo_dependents(repo_name, &consumers)
        .await?
    {
        info!("Cross-repo link removed (reverse sweep): '{former}' -> '{repo_name}'");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
    /// return nothing.
    #[test]
    fn test_build_dependency_kind_string_matches_cypher_literal() {
        assert_eq!(EntityKind::BuildDependency.to_string(), "build_dependency");
    }

    fn probes(language: &str, name: &str) -> Vec<(&'static str, String, String)> {
        let dependency = BuildDependencyRow {
            name: name.to_string(),
            language: language.to_string(),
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
