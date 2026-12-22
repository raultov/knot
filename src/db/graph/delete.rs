use anyhow::{Context, Result};
use neo4rs::query;
use tracing::warn;

use super::GraphDb;

/// Extension trait for deletion operations.
#[expect(
    async_fn_in_trait,
    reason = "async trait method is required for the db interfaces"
)]
pub trait DeleteExt {
    async fn delete_by_repo(&self, repo_name: &str) -> Result<()>;
    async fn delete_by_file_paths(&self, repo_name: &str, file_paths: &[String]) -> Result<()>;
    async fn delete_repository(&self, repo_name: &str) -> Result<()>;
    /// Delete the `DEPENDS_ON` edges from `repo_name` to every repository
    /// not in `keep`, and return the names of those repositories.
    async fn delete_stale_repo_dependencies(
        &self,
        repo_name: &str,
        keep: &[String],
    ) -> Result<Vec<String>>;
    /// Delete the `DEPENDS_ON` edges to `repo_name` from every repository
    /// not in `keep`, and return the names of those repositories.
    async fn delete_stale_repo_dependents(
        &self,
        repo_name: &str,
        keep: &[String],
    ) -> Result<Vec<String>>;
}

impl DeleteExt for GraphDb {
    /// Delete all entity nodes (and their relationships) whose `repo_name`
    /// exactly matches the provided name. Called before a full re-index.
    async fn delete_by_repo(&self, repo_name: &str) -> Result<()> {
        warn!(
            "Deleting existing graph nodes for repo '{}' from Neo4j",
            repo_name
        );

        self.graph
            .run(
                query(
                    "MATCH (e:Entity)
                     WHERE e.repo_name = $repo_name
                     DETACH DELETE e",
                )
                .param("repo_name", repo_name),
            )
            .await
            .context("Failed to delete existing Neo4j nodes")?;
        // The targets of the edges other repositories lost into this one: a
        // run that wipes it to index it again has read them before.
        self.graph
            .run(
                query("MATCH (t:MissingEntity {repo_name: $repo_name}) DETACH DELETE t")
                    .param("repo_name", repo_name),
            )
            .await
            .context("Failed to delete existing Neo4j missing entities")?;

        Ok(())
    }

    /// Delete entity nodes for specific file paths (incremental mode).
    ///
    /// Called when files are modified or deleted to remove stale nodes
    /// before re-indexing only the changed files.
    async fn delete_by_file_paths(&self, repo_name: &str, file_paths: &[String]) -> Result<()> {
        if file_paths.is_empty() {
            return Ok(());
        }

        warn!(
            "Deleting {} file(s) from repo '{}' in Neo4j (incremental mode)",
            file_paths.len(),
            repo_name
        );

        self.graph
            .run(
                query(
                    "MATCH (e:Entity)
                     WHERE e.repo_name = $repo_name AND e.file_path IN $file_paths
                     DETACH DELETE e",
                )
                .param("repo_name", repo_name)
                .param("file_paths", file_paths),
            )
            .await
            .context("Failed to delete Neo4j nodes by file paths")?;

        Ok(())
    }

    /// Delete a Repository node and its DEPENDS_ON edges when a repo is cleaned.
    async fn delete_repository(&self, repo_name: &str) -> Result<()> {
        warn!(
            "Deleting :Repository node for repo '{}' from Neo4j",
            repo_name
        );

        self.graph
            .run(
                query(
                    "MATCH (r:Repository {name: $repo_name})
                     DETACH DELETE r",
                )
                .param("repo_name", repo_name),
            )
            .await
            .context("Failed to delete :Repository node")?;

        Ok(())
    }

    /// A repository's `DEPENDS_ON` edges follow its current build
    /// declarations: the edges to repositories they no longer resolve to
    /// are deleted (issue #68).
    async fn delete_stale_repo_dependencies(
        &self,
        repo_name: &str,
        keep: &[String],
    ) -> Result<Vec<String>> {
        self.delete_depends_on_edges(
            "(:Repository {name: $repo_name})-[d:DEPENDS_ON]->(other:Repository)",
            repo_name,
            keep,
        )
        .await
    }

    /// They follow the identity of the repository they lead to as well: once
    /// it changed or is gone, its former consumers no longer resolve to it
    /// (issue #185).
    async fn delete_stale_repo_dependents(
        &self,
        repo_name: &str,
        keep: &[String],
    ) -> Result<Vec<String>> {
        self.delete_depends_on_edges(
            "(other:Repository)-[d:DEPENDS_ON]->(:Repository {name: $repo_name})",
            repo_name,
            keep,
        )
        .await
    }
}

impl GraphDb {
    /// Delete the `DEPENDS_ON` edges `d` of `pattern` whose `other`
    /// repository is not in `keep`, and return the names of those.
    async fn delete_depends_on_edges(
        &self,
        pattern: &str,
        repo_name: &str,
        keep: &[String],
    ) -> Result<Vec<String>> {
        let cypher = format!(
            "MATCH {pattern}
             WHERE NOT other.name IN $keep
             DELETE d
             RETURN other.name AS other_repo
             ORDER BY other_repo"
        );
        self.column_strings(
            query(&cypher)
                .param("repo_name", repo_name)
                .param("keep", keep.to_vec()),
            "other_repo",
            "Failed to delete stale DEPENDS_ON relationships",
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::super::GraphDb;
    use super::DeleteExt;
    use crate::db::graph::connection::ConnectExt;

    #[ignore = "requires local Neo4j instance running on bolt://localhost:7687"]
    #[tokio::test]
    async fn test_graph_db_delete_by_repo() {
        let graph_db = GraphDb::connect("bolt://localhost:7687", "neo4j", "password")
            .await
            .expect("Failed to connect to Neo4j");

        let result = graph_db.delete_by_repo("nonexistent-test-repo").await;
        // Should not fail even if repo doesn't exist
        assert!(result.is_ok());
    }

    #[ignore = "requires local Neo4j instance running on bolt://localhost:7687"]
    #[tokio::test]
    async fn test_graph_db_delete_by_file_paths() {
        let graph_db = GraphDb::connect("bolt://localhost:7687", "neo4j", "password")
            .await
            .expect("Failed to connect to Neo4j");

        let file_paths = vec![
            "/test/path/File1.java".to_string(),
            "/test/path/File2.java".to_string(),
        ];

        let result = graph_db
            .delete_by_file_paths("nonexistent-test-repo", &file_paths)
            .await;
        // Should not fail even if repo/files don't exist
        assert!(result.is_ok());
    }

    #[ignore = "requires local Neo4j instance running on bolt://localhost:7687"]
    #[tokio::test]
    async fn test_graph_db_delete_by_file_paths_empty() {
        let graph_db = GraphDb::connect("bolt://localhost:7687", "neo4j", "password")
            .await
            .expect("Failed to connect to Neo4j");

        let result = graph_db.delete_by_file_paths("test-repo", &[]).await;
        // Should return Ok immediately without querying
        assert!(result.is_ok());
    }
}
