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
    /// Delete the edge from `from_repo` to `to_repo`, whatever its type.
    async fn delete_repo_dependency(&self, from_repo: &str, to_repo: &str) -> Result<()>;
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

    /// Delete a Repository node and its edges when a repo is cleaned.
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

    async fn delete_repo_dependency(&self, from_repo: &str, to_repo: &str) -> Result<()> {
        self.graph
            .run(
                query(
                    "MATCH (:Repository {name: $from_repo})
                           -[d:DEPENDS_ON|FIXTURES_DEPEND_ON]->
                           (:Repository {name: $to_repo})
                     DELETE d",
                )
                .param("from_repo", from_repo)
                .param("to_repo", to_repo),
            )
            .await
            .with_context(|| format!("Failed to delete the edge from '{from_repo}' to '{to_repo}'"))
    }
}

#[cfg(test)]
mod tests {
    use super::DeleteExt;
    use crate::db::graph::test_utils::connect_test_db;

    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_graph_db_delete_by_repo() {
        let graph_db = connect_test_db().await;

        let result = graph_db.delete_by_repo("nonexistent-test-repo").await;
        // Should not fail even if repo doesn't exist
        assert!(result.is_ok());
    }

    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_graph_db_delete_by_file_paths() {
        let graph_db = connect_test_db().await;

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

    #[ignore = "requires the E2E Neo4j (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_graph_db_delete_by_file_paths_empty() {
        let graph_db = connect_test_db().await;

        let result = graph_db.delete_by_file_paths("test-repo", &[]).await;
        // Should return Ok immediately without querying
        assert!(result.is_ok());
    }
}
