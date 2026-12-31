use std::collections::HashMap;

use anyhow::{Context, Result};
use neo4rs::{DetachedRowStream, query};
use tracing::info;

use super::GraphDb;

impl GraphDb {
    /// Runs `q` and returns its `column` as strings; `context` describes a
    /// failure to run it.
    pub(super) async fn column_strings(
        &self,
        q: neo4rs::Query,
        column: &str,
        context: &'static str,
    ) -> Result<Vec<String>> {
        let mut rows = self.graph.execute(q).await.context(context)?;
        Ok(collect_column_strings(&mut rows, column).await)
    }

    /// The same with two `columns`, as pairs, failing if a row cannot be read.
    pub(super) async fn column_pairs(
        &self,
        q: neo4rs::Query,
        columns: [&str; 2],
        context: &'static str,
    ) -> Result<Vec<(String, String)>> {
        let mut rows = self.graph.execute(q).await.context(context)?;
        collect_column_pairs(&mut rows, columns)
            .await
            .context(context)
    }
}

async fn collect_column_strings(rows: &mut DetachedRowStream, column: &str) -> Vec<String> {
    let mut result = Vec::new();
    while let Ok(Some(row)) = rows.next().await {
        if let Ok(val) = row.get::<String>(column) {
            result.push(val);
        }
    }
    result
}

async fn collect_column_pairs(
    rows: &mut DetachedRowStream,
    [a, b]: [&str; 2],
) -> Result<Vec<(String, String)>> {
    let mut result = Vec::new();
    while let Some(row) = rows.next().await? {
        if let (Ok(a), Ok(b)) = (row.get::<String>(a), row.get::<String>(b)) {
            result.push((a, b));
        }
    }
    Ok(result)
}

/// The columns of `row` telling the identity of a repository.
fn repo_identity(row: &neo4rs::Row) -> RepoIdentity {
    let column = |name: &str| row.get::<String>(name).unwrap_or_default();
    RepoIdentity {
        build_system: column("build_system"),
        group_id: column("group_id"),
        artifact_id: column("artifact_id"),
        version: column("version"),
    }
}

/// Extension trait for repository dependency query operations.
#[expect(
    async_fn_in_trait,
    reason = "async trait method is required for the db interfaces"
)]
pub trait RepoQueryExt {
    async fn find_repo_dependencies(&self, repo_name: &str, max_depth: u32) -> Result<Vec<String>>;
    async fn find_repo_dependents(&self, repo_name: &str, max_depth: u32) -> Result<Vec<String>>;
    async fn find_build_dependencies(&self, repo_name: &str) -> Result<Vec<BuildDependencyRow>>;
    /// [`RepoQueryExt::find_build_dependencies`] of several repositories, each
    /// after the one declaring it. Used by cross-repo linking so a consumer
    /// whose manifest is unchanged still links newly indexed dependencies.
    async fn find_declared_dependencies(
        &self,
        repo_names: &[String],
    ) -> Result<Vec<(String, BuildDependencyRow)>>;
    async fn find_repository_identity(&self, repo_name: &str) -> Result<Option<RepoIdentity>>;
    /// The identity of every repository, after its name.
    async fn find_repository_identities(&self) -> Result<Vec<(String, RepoIdentity)>>;
    async fn find_project_identities(&self, repo_name: &str) -> Result<Vec<ProjectIdentityRow>>;
    /// The artifacts any repository builds under one of `fqns`, those of its
    /// `project_identity` entities (`maven:qa.lib:lib-api`).
    async fn find_built_artifacts(&self, fqns: &[String]) -> Result<Vec<BuiltArtifact>>;
    async fn find_dependency_candidates(
        &self,
        needles: &[String],
        exclude_repo: &str,
    ) -> Result<Vec<(String, BuildDependencyRow)>>;
    /// The `DEPENDS_ON` edges from `repo_names`, as (consumer, dependency).
    async fn find_direct_dependencies(
        &self,
        repo_names: &[String],
    ) -> Result<Vec<(String, String)>>;
    /// The embedding-model markers of the requested repositories.
    ///
    /// An empty `repo_names` slice ⇒ every `:Repository` node. Repositories
    /// indexed before the marker existed come back with `None` fields (the
    /// startup guard treats them as legacy and infers the model from the
    /// collection dimension).
    async fn repo_embed_markers(
        &self,
        repo_names: &[String],
    ) -> Result<Vec<crate::startup_guard::RepoEmbedMarker>>;
    /// Whether the graph holds any entity of `repo_name`.
    async fn holds_repo(&self, repo_name: &str) -> Result<bool>;
    /// Shared traversal behind [`RepoQueryExt::find_repo_dependencies`] and
    /// [`RepoQueryExt::find_repo_dependents`]: the two directions differ only
    /// in the edge pattern.
    async fn traverse_depends_on(
        &self,
        repo_name: &str,
        max_depth: u32,
        reverse: bool,
    ) -> Result<Vec<String>>;
    /// The `DEPENDS_ON` edges reached by [`RepoQueryExt::traverse_depends_on`],
    /// as `(parent, child)` pairs oriented away from `repo_name`.
    async fn depends_on_edges(
        &self,
        repo_name: &str,
        max_depth: u32,
        reverse: bool,
    ) -> Result<Vec<(String, String)>>;
    async fn list_repositories(&self) -> Result<Vec<serde_json::Value>>;
}

/// Build-system identity recorded on a `:Repository` node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoIdentity {
    pub build_system: String,
    pub group_id: String,
    pub artifact_id: String,
    pub version: String,
}

/// A `build_dependency` entity: a dependency as one manifest declares it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct BuildDependencyRow {
    pub name: String,
    /// The language of the manifest (`xml` for a `pom.xml`, `gradle`,
    /// `toml`, …), which tells how to read `name` (issue #186).
    pub language: String,
}

/// A `project_identity` entity: what one manifest declares the project to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectIdentityRow {
    pub fqn: String,
    pub file_path: String,
    pub signature: Option<String>,
    /// See [`crate::models::ParsedEntity::given_names`].
    pub given_names: Vec<String>,
}

/// An artifact a repository builds, as one of its manifests identifies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltArtifact {
    pub repo_name: String,
    pub fqn: String,
    /// The manifest.
    pub file_path: String,
    /// Whether the manifest keeps it from being published: `"private": true`
    /// in a `package.json`.
    pub is_private: bool,
}

impl GraphDb {
    /// The `repo_name`, `dep_name` and `language` columns of `q`, which reads
    /// `build_dependency` entities; `context` describes a failure to run it.
    async fn declared_dependencies(
        &self,
        q: neo4rs::Query,
        context: &'static str,
    ) -> Result<Vec<(String, BuildDependencyRow)>> {
        let mut rows = self.graph.execute(q).await.context(context)?;
        let mut declared = Vec::new();
        while let Some(row) = rows.next().await.context(context)? {
            if let (Ok(repo_name), Ok(name)) = (row.get("repo_name"), row.get("dep_name")) {
                let language = row.get("language").unwrap_or_default();
                declared.push((repo_name, BuildDependencyRow { name, language }));
            }
        }
        Ok(declared)
    }
}

impl RepoQueryExt for GraphDb {
    /// Find all repositories that this repo depends on (transitive, up to max_depth).
    async fn find_repo_dependencies(&self, repo_name: &str, max_depth: u32) -> Result<Vec<String>> {
        self.traverse_depends_on(repo_name, max_depth, false).await
    }

    /// Find all repositories that depend on this repo (reverse lookup,
    /// transitive, up to max_depth).
    async fn find_repo_dependents(&self, repo_name: &str, max_depth: u32) -> Result<Vec<String>> {
        self.traverse_depends_on(repo_name, max_depth, true).await
    }

    /// All persisted `build_dependency` entities of a repository, including
    /// those from manifests that the current incremental batch did not
    /// reparse.
    async fn find_build_dependencies(&self, repo_name: &str) -> Result<Vec<BuildDependencyRow>> {
        let declared = self
            .find_declared_dependencies(&[repo_name.to_string()])
            .await?;
        Ok(declared
            .into_iter()
            .map(|(_, dependency)| dependency)
            .collect())
    }

    async fn find_declared_dependencies(
        &self,
        repo_names: &[String],
    ) -> Result<Vec<(String, BuildDependencyRow)>> {
        let q = query(
            "MATCH (e:Entity)
             WHERE e.kind = 'build_dependency' AND e.repo_name IN $repo_names
             RETURN DISTINCT e.repo_name AS repo_name, e.name AS dep_name,
                    coalesce(e.language, '') AS language
             ORDER BY repo_name, dep_name, language",
        )
        .param("repo_names", repo_names.to_vec());
        self.declared_dependencies(q, "Failed to query persisted build dependencies")
            .await
    }

    /// The build-system identity recorded on a `:Repository` node, or `None`
    /// when no such repository node exists (never indexed).
    async fn find_repository_identity(&self, repo_name: &str) -> Result<Option<RepoIdentity>> {
        let mut rows = self
            .graph
            .execute(
                query(
                    "MATCH (r:Repository {name: $repo_name})
                     RETURN coalesce(r.build_system, '') AS build_system,
                            coalesce(r.group_id, '')     AS group_id,
                            coalesce(r.artifact_id, '')  AS artifact_id,
                            coalesce(r.version, '')      AS version",
                )
                .param("repo_name", repo_name),
            )
            .await
            .context("Failed to query repository identity")?;
        if let Ok(Some(row)) = rows.next().await {
            return Ok(Some(repo_identity(&row)));
        }
        Ok(None)
    }

    async fn find_repository_identities(&self) -> Result<Vec<(String, RepoIdentity)>> {
        let context = "Failed to query the identities of the repositories";
        let mut rows = self
            .graph
            .execute(query(
                "MATCH (r:Repository)
                 RETURN r.name AS repo_name,
                        coalesce(r.build_system, '') AS build_system,
                        coalesce(r.group_id, '')     AS group_id,
                        coalesce(r.artifact_id, '')  AS artifact_id,
                        coalesce(r.version, '')      AS version",
            ))
            .await
            .context(context)?;
        let mut identities = Vec::new();
        while let Some(row) = rows.next().await.context(context)? {
            if let Ok(repo_name) = row.get("repo_name") {
                identities.push((repo_name, repo_identity(&row)));
            }
        }
        Ok(identities)
    }

    /// The `project_identity` entities of a repository, the manifests an
    /// incremental batch did not re-parse included (issue #135).
    async fn find_project_identities(&self, repo_name: &str) -> Result<Vec<ProjectIdentityRow>> {
        let mut rows = self
            .graph
            .execute(
                query(
                    "MATCH (e:Entity {kind: 'project_identity', repo_name: $repo_name})
                     RETURN e.fqn AS fqn, coalesce(e.file_path, '') AS file_path,
                            e.signature AS signature,
                            coalesce(e.given_names, []) AS given_names",
                )
                .param("repo_name", repo_name),
            )
            .await
            .context("Failed to query persisted project identities")?;
        let mut identities = Vec::new();
        while let Some(row) = rows
            .next()
            .await
            .context("Failed to fetch a project identity")?
        {
            let Ok(fqn) = row.get::<String>("fqn") else {
                continue;
            };
            identities.push(ProjectIdentityRow {
                fqn,
                file_path: row.get("file_path").unwrap_or_default(),
                signature: row.get::<Option<String>>("signature").ok().flatten(),
                given_names: row.get("given_names").unwrap_or_default(),
            });
        }
        Ok(identities)
    }

    /// The index on `kind` finds the manifests of the whole graph, which are few:
    /// left to choose, the planner looks each of the hundreds of `fqns` of a large
    /// repository up in a text index, ten times slower (measured with PROFILE).
    /// The `"private": true` of a `package.json` is an entity of its own, which
    /// every index has: no need to index a repository again to know it.
    async fn find_built_artifacts(&self, fqns: &[String]) -> Result<Vec<BuiltArtifact>> {
        let context = "Failed to query the repositories building an artifact";
        let mut rows = self
            .graph
            .execute(
                query(
                    "MATCH (e:Entity)
                     USING INDEX e:Entity(kind)
                     WHERE e.kind = 'project_identity' AND e.fqn IN $fqns
                     RETURN e.repo_name AS repo_name, e.fqn AS fqn,
                            coalesce(e.file_path, '') AS file_path,
                            EXISTS { (:Entity {repo_name: e.repo_name,
                                fqn: e.repo_name + ':' + e.file_path + ':private',
                                signature: 'true'}) } AS is_private",
                )
                .param("fqns", fqns.to_vec()),
            )
            .await
            .context(context)?;
        let mut artifacts = Vec::new();
        while let Some(row) = rows.next().await.context(context)? {
            if let (Ok(repo_name), Ok(fqn)) = (row.get("repo_name"), row.get("fqn")) {
                artifacts.push(BuiltArtifact {
                    repo_name,
                    fqn,
                    file_path: row.get("file_path").unwrap_or_default(),
                    is_private: row.get("is_private").unwrap_or_default(),
                });
            }
        }
        Ok(artifacts)
    }

    /// Graph-wide candidates for the reverse dependency sweep: every
    /// `build_dependency` entity name that contains one of `needles`, together
    /// with the repository that declares it, excluding `exclude_repo`.
    ///
    /// `kind` is deliberately a `WHERE` filter rather than an inline map
    /// pattern so the planner selects a `NodeIndexContainsScan` on the
    /// `entity_name_text` TEXT index for each needle (verified with PROFILE).
    /// Do not inline it.
    async fn find_dependency_candidates(
        &self,
        needles: &[String],
        exclude_repo: &str,
    ) -> Result<Vec<(String, BuildDependencyRow)>> {
        let q = query(
            "UNWIND $needles AS needle
             MATCH (e:Entity)
             WHERE e.name CONTAINS needle
               AND e.kind = 'build_dependency'
               AND e.repo_name <> $exclude_repo
             RETURN DISTINCT e.repo_name AS repo_name, e.name AS dep_name,
                    coalesce(e.language, '') AS language
             ORDER BY repo_name, dep_name, language",
        )
        .param("needles", needles.to_vec())
        .param("exclude_repo", exclude_repo);
        self.declared_dependencies(q, "Failed to query dependency candidates for reverse sweep")
            .await
    }

    async fn find_direct_dependencies(
        &self,
        repo_names: &[String],
    ) -> Result<Vec<(String, String)>> {
        let q = query(
            "MATCH (consumer:Repository)-[:DEPENDS_ON]->(on:Repository)
             WHERE consumer.name IN $repo_names
             RETURN consumer.name AS consumer, on.name AS repo_name
             ORDER BY consumer, repo_name",
        )
        .param("repo_names", repo_names.to_vec());
        self.column_pairs(
            q,
            ["consumer", "repo_name"],
            "Failed to query the DEPENDS_ON edges of repositories",
        )
        .await
    }

    async fn repo_embed_markers(
        &self,
        repo_names: &[String],
    ) -> Result<Vec<crate::startup_guard::RepoEmbedMarker>> {
        // Empty name list ⇒ every repository node.
        let (where_clause, param) = if repo_names.is_empty() {
            ("", None)
        } else {
            (" WHERE r.name IN $repo_names", Some(repo_names.to_vec()))
        };
        let cypher = format!(
            "MATCH (r:Repository){where_clause}
             RETURN r.name AS repo_name,
                    coalesce(r.embed_model, '') AS embed_model,
                    coalesce(r.embed_dim, -1) AS embed_dim,
                    coalesce(r.qdrant_collection, '') AS qdrant_collection
             ORDER BY r.name"
        );
        let q = match &param {
            Some(names) => query(&cypher).param("repo_names", names.to_vec()),
            None => query(&cypher),
        };
        let mut rows = self
            .graph
            .execute(q)
            .await
            .context("Failed to query :Repository embed markers")?;

        let mut markers = Vec::new();
        while let Ok(Some(row)) = rows.next().await {
            let name = row.get::<String>("repo_name").unwrap_or_default();
            let model = row.get::<String>("embed_model").unwrap_or_default();
            let dim = row.get::<i64>("embed_dim").unwrap_or(-1);
            let collection = row.get::<String>("qdrant_collection").unwrap_or_default();
            markers.push(crate::startup_guard::RepoEmbedMarker::from_row(
                name, model, dim, collection,
            ));
        }
        Ok(markers)
    }

    async fn holds_repo(&self, repo_name: &str) -> Result<bool> {
        let first = self
            .column_strings(
                query("MATCH (e:Entity {repo_name: $repo_name}) RETURN e.uuid AS uuid LIMIT 1")
                    .param("repo_name", repo_name),
                "uuid",
                "Failed to look up this repository's entities",
            )
            .await?;
        Ok(!first.is_empty())
    }

    /// Traverse the `DEPENDS_ON` graph from `repo_name` up to `max_depth`
    /// hops, in the requested direction (forward = dependencies of the repo,
    /// reverse = repositories that depend on it).
    ///
    /// One shared builder keeps the forward and reverse queries in lockstep
    /// (same depth semantics, same self-exclusion, same ordering) — the two
    /// directions differ only in the edge pattern, so two handwritten
    /// builders would be a drift hazard and a near-duplicate pair.
    async fn traverse_depends_on(
        &self,
        repo_name: &str,
        max_depth: u32,
        reverse: bool,
    ) -> Result<Vec<String>> {
        let edges = self.depends_on_edges(repo_name, max_depth, reverse).await?;
        let names: Vec<String> = edges
            .into_iter()
            .map(|(_, child)| child)
            .filter(|child| child != repo_name)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();

        info!(
            "Found {} {} of '{repo_name}' (depth {max_depth})",
            names.len(),
            if reverse {
                "dependents"
            } else {
                "dependencies"
            }
        );
        Ok(names)
    }

    /// The `DEPENDS_ON` edges on the paths of at most `max_depth` hops from
    /// `repo_name`, as `(parent, child)` pairs oriented away from it: forward,
    /// a repository and one it depends on; reverse, a repository and one
    /// depending on it. [`crate::cli_tools::run_deps`] builds the tree of
    /// the answer from them (issue #173).
    async fn depends_on_edges(
        &self,
        repo_name: &str,
        max_depth: u32,
        reverse: bool,
    ) -> Result<Vec<(String, String)>> {
        let (pattern, parent, child) = if reverse {
            (
                format!(
                    "MATCH p = (:Repository)-[:DEPENDS_ON*1..{max_depth}]->(:Repository {{name: $repo_name}})"
                ),
                "endNode(rel)",
                "startNode(rel)",
            )
        } else {
            (
                format!(
                    "MATCH p = (:Repository {{name: $repo_name}})-[:DEPENDS_ON*1..{max_depth}]->(:Repository)"
                ),
                "startNode(rel)",
                "endNode(rel)",
            )
        };
        let cypher = format!(
            "{pattern}
             UNWIND relationships(p) AS rel
             WITH DISTINCT {parent}.name AS parent, {child}.name AS child
             RETURN parent, child
             ORDER BY parent, child"
        );
        let mut rows = self
            .graph
            .execute(query(&cypher).param("repo_name", repo_name))
            .await
            .with_context(|| {
                format!(
                    "Failed to query {} of '{repo_name}' (depth {max_depth})",
                    if reverse {
                        "dependents"
                    } else {
                        "dependencies"
                    }
                )
            })?;
        collect_column_pairs(&mut rows, ["parent", "child"]).await
    }

    /// List all indexed repositories with their entity count, file count, build
    /// system, and the most common language across their entities.
    ///
    /// The `:Repository` node carries build-system metadata (build_system,
    /// group_id, artifact_id, version) but **not** a `language` property.
    /// Language is therefore derived from the `language` property of the
    /// repository's entities by picking the most frequently occurring value.
    /// Entities are joined to repositories through the `repo_name` property
    /// (there is no explicit `BELONGS_TO` relationship in the graph).
    async fn list_repositories(&self) -> Result<Vec<serde_json::Value>> {
        let mut rows = self
            .graph
            .execute(
                query(
                    "MATCH (r:Repository)
                 OPTIONAL MATCH (e:Entity) WHERE e.repo_name = r.name
                 WITH r,
                      [l IN collect(e.language) WHERE l IS NOT NULL] AS languages,
                      [l IN collect(CASE WHEN e.kind IN $markup_kinds THEN null
                                         ELSE e.language END)
                       WHERE l IS NOT NULL] AS non_markup_languages,
                      collect(DISTINCT e.file_path) AS files
                 RETURN r.name AS name,
                        size(languages) AS entity_count,
                        size([f IN files WHERE f IS NOT NULL]) AS file_count,
                        coalesce(r.build_system, '') AS build_system,
                        languages, non_markup_languages
                 ORDER BY r.name",
                )
                .param(
                    "markup_kinds",
                    crate::cli_tools::explore_file::MARKUP_KINDS
                        .iter()
                        .map(|kind| kind.to_string())
                        .collect::<Vec<_>>(),
                ),
            )
            .await
            .context("Failed to query repository list from Neo4j")?;

        let mut results = Vec::new();
        while let Ok(Some(row)) = rows.next().await {
            let name = row.get::<String>("name").unwrap_or_default();
            let entity_count = row.get::<i64>("entity_count").unwrap_or(0);
            let file_count = row.get::<i64>("file_count").unwrap_or(0);
            let build_system = row.get::<String>("build_system").unwrap_or_default();
            let languages: Vec<String> = row.get::<Vec<String>>("languages").unwrap_or_default();
            let non_markup: Vec<String> = row
                .get::<Vec<String>>("non_markup_languages")
                .unwrap_or_default();

            let primary_language = primary_language(&non_markup, &languages, &build_system);

            results.push(serde_json::json!({
                "name": name,
                "entity_count": entity_count,
                "file_count": file_count,
                "build_system": build_system,
                "primary_language": primary_language,
            }));
        }

        info!("Listed {} indexed repositories", results.len());
        Ok(results)
    }
}

/// Languages of source code, as the parsers name them. Documentation,
/// markup, stylesheets and configuration (`markdown`, `html`, `css`, `yaml`,
/// `json`, `toml`, `xml`, …) are not.
const CODE_LANGUAGES: &[&str] = &[
    "c",
    "cpp",
    "csharp",
    "groovy",
    "java",
    "javascript",
    "kotlin",
    "objc",
    "objcpp",
    "python",
    "rust",
    "typescript",
    "vcc",
    "vcl",
    "vtc",
];

/// The languages a build system builds.
fn build_system_languages(build_system: &str) -> &'static [&'static str] {
    match build_system {
        "cargo" => &["rust"],
        "maven" | "gradle" => &["java", "kotlin", "groovy"],
        "npm" => &["typescript", "javascript"],
        "nuget" => &["csharp"],
        _ => &[],
    }
}

/// The primary language of a repository whose entities have `languages`,
/// `non_markup` being those of the entities that are not HTML ids or CSS
/// class tokens (issue #174): the most common language of source code,
/// within the family of its build system when that family is present (a
/// Cargo crate vendoring C++ is a Rust repository), and the most common of
/// all only when the repository holds no code. Documentation and stylesheets
/// never outnumber the code, nor do the `className` tokens of a `.tsx` file,
/// stored as `javascript` (issue #177).
fn primary_language(non_markup: &[String], languages: &[String], build_system: &str) -> String {
    let within = |allowed: &[&str]| -> Vec<String> {
        non_markup
            .iter()
            .filter(|lang| allowed.contains(&lang.as_str()))
            .cloned()
            .collect()
    };
    let built = within(build_system_languages(build_system));
    if !built.is_empty() {
        return most_common_language(&built);
    }
    let code = within(CODE_LANGUAGES);
    if !code.is_empty() {
        return most_common_language(&code);
    }
    most_common_language(languages)
}

/// Pick the most common non-empty string from `languages`; a tie goes to the
/// first name in alphabetical order.
///
/// Returns an empty string when the slice is empty, so callers can safely use
/// the result as a display value without further null handling.
fn most_common_language(languages: &[String]) -> String {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for lang in languages {
        if lang.is_empty() {
            continue;
        }
        *counts.entry(lang.as_str()).or_insert(0) += 1;
    }
    counts
        .into_iter()
        .max_by(|(a, count_a), (b, count_b)| count_a.cmp(count_b).then_with(|| b.cmp(a)))
        .map(|(lang, _)| lang.to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{most_common_language, primary_language};

    fn langs(counts: &[(&str, usize)]) -> Vec<String> {
        counts
            .iter()
            .flat_map(|(lang, n)| std::iter::repeat_n(lang.to_string(), *n))
            .collect()
    }

    /// Issue #174: documentation and stylesheets never outnumber the code,
    /// and the build system's family wins over vendored code.
    #[test]
    fn test_primary_language_counts_code_within_the_build_system() {
        let puppeteer = langs(&[("markdown", 900), ("typescript", 700), ("javascript", 50)]);
        assert_eq!(
            primary_language(&puppeteer, &puppeteer, "npm"),
            "typescript"
        );
        let petclinic = langs(&[("css", 4000), ("html", 600), ("java", 300)]);
        assert_eq!(primary_language(&petclinic, &petclinic, "gradle"), "java");
        let vendored = langs(&[("cpp", 9000), ("c", 2000), ("rust", 900)]);
        assert_eq!(primary_language(&vendored, &vendored, "cargo"), "rust");
        // No code of the build system's family: the most common code.
        let scripts = langs(&[("markdown", 50), ("python", 10), ("javascript", 3)]);
        assert_eq!(primary_language(&scripts, &scripts, "npm"), "javascript");
        assert_eq!(primary_language(&scripts, &scripts, "none"), "python");
        // No code at all: the most common of everything.
        let docs = langs(&[("markdown", 5), ("yaml", 2)]);
        assert_eq!(primary_language(&docs, &docs, "none"), "markdown");
        assert_eq!(primary_language(&[], &[], "cargo"), "");
    }

    /// Issue #177: the `className` tokens of a `.tsx` file never outnumber
    /// its TypeScript, and count only in a repository without code.
    #[test]
    fn test_primary_language_ignores_markup_tokens() {
        let code = langs(&[("typescript", 1), ("json", 1)]);
        let all = langs(&[("typescript", 1), ("json", 1), ("javascript", 18)]);
        assert_eq!(primary_language(&code, &all, "npm"), "typescript");
        assert_eq!(primary_language(&code, &all, "none"), "typescript");
        let page = langs(&[("html", 9)]);
        assert_eq!(primary_language(&[], &page, "none"), "html");
    }

    #[test]
    fn test_most_common_language_empty() {
        assert_eq!(most_common_language(&[]), "");
    }

    #[test]
    fn test_most_common_language_single() {
        assert_eq!(most_common_language(&["rust".to_string()]), "rust");
    }

    #[test]
    fn test_most_common_language_picks_winner() {
        let langs = vec![
            "rust".to_string(),
            "rust".to_string(),
            "java".to_string(),
            "kotlin".to_string(),
        ];
        assert_eq!(most_common_language(&langs), "rust");
    }

    #[test]
    fn test_most_common_language_skips_empty() {
        let langs = vec!["".to_string(), "rust".to_string(), "rust".to_string()];
        assert_eq!(most_common_language(&langs), "rust");
    }

    #[test]
    fn test_most_common_language_all_empty() {
        let langs = vec!["".to_string(), "".to_string()];
        assert_eq!(most_common_language(&langs), "");
    }

    #[test]
    fn test_most_common_language_tie_keeps_one_deterministically() {
        // A tie goes to the first name in alphabetical order, whatever the
        // HashMap iteration order.
        let langs = vec!["rust".to_string(), "java".to_string()];
        assert_eq!(most_common_language(&langs), "java");
    }
}
