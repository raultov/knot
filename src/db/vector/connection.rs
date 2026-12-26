use anyhow::{Context, Result};
use qdrant_client::qdrant::{
    CreateCollectionBuilder, CreateFieldIndexCollectionBuilder, Distance, FieldType,
    VectorParamsBuilder,
};
use qdrant_client::{Qdrant, QdrantBuilder};
use tracing::info;

use super::VectorDb;

/// Client configuration shared by every Qdrant connection.
///
/// The client's built-in version check is disabled: on a client/server minor
/// version gap (or an unreachable server) it `println!`s a warning to stdout,
/// which corrupts `knot … -o json` output and the `knot-mcp` stdio JSON-RPC
/// stream. It also costs a blocking health-check round trip per client.
fn client_builder(url: &str) -> QdrantBuilder {
    Qdrant::from_url(url)
        .timeout(std::time::Duration::from_secs(300))
        .connect_timeout(std::time::Duration::from_secs(10))
        .skip_compatibility_check()
}

/// Probe the real stored vector dimension of a Qdrant collection.
///
/// `None` ⇒ the collection does not exist (a fresh deployment — the guard
/// ladder never blocks on it). Shared by every knot binary's startup guard
/// (`crate::startup_guard`); knot-server should call this instead of
/// keeping its own `vector_guard` copy.
pub async fn probe_collection_dim(url: &str, collection: &str) -> Result<Option<u64>> {
    let client = client_builder(url)
        .build()
        .context("Failed to build Qdrant client for the collection-dimension probe")?;

    let exists = client
        .collection_exists(collection)
        .await
        .context("Failed to check collection existence during the dimension probe")?;
    if !exists {
        return Ok(None);
    }

    let info = client
        .collection_info(collection)
        .await
        .context("Failed to query collection info during the dimension probe")?;

    let dim = info
        .result
        .as_ref()
        .and_then(|i| i.config.as_ref())
        .and_then(|c| c.params.as_ref())
        .and_then(|p| p.vectors_config.as_ref())
        .and_then(|vc| match vc.config {
            Some(qdrant_client::qdrant::vectors_config::Config::Params(ref p)) => Some(p.size),
            _ => None,
        });
    Ok(dim)
}

/// Extension trait for connection and initialization operations.
#[expect(
    async_fn_in_trait,
    reason = "async trait method is required for the db interfaces"
)]
pub trait VectorConnectExt {
    async fn connect(url: &str, collection: &str, embed_dim: u64) -> Result<Self>
    where
        Self: Sized;
    async fn ensure_collection(&self) -> Result<()>;
}

impl VectorConnectExt for VectorDb {
    /// Connect to Qdrant and return a ready-to-use [`VectorDb`].
    async fn connect(url: &str, collection: &str, embed_dim: u64) -> Result<VectorDb> {
        let client = client_builder(url)
            .build()
            .context("Failed to build Qdrant client")?;

        Ok(VectorDb {
            client,
            collection: collection.to_owned(),
            embed_dim,
        })
    }

    /// Ensure the collection exists; create it with cosine distance if not.
    /// Also ensures a Keyword payload index on 'repo_name' for optimized multi-repo queries.
    async fn ensure_collection(&self) -> Result<()> {
        let exists = self
            .client
            .collection_exists(&self.collection)
            .await
            .context("Failed to check collection existence")?;

        if !exists {
            info!(
                "Creating Qdrant collection '{}' (dim={}, distance=Cosine)",
                self.collection, self.embed_dim
            );

            let created = self
                .client
                .create_collection(
                    CreateCollectionBuilder::new(&self.collection)
                        .vectors_config(VectorParamsBuilder::new(self.embed_dim, Distance::Cosine)),
                )
                .await;
            if let Err(error) = created {
                // Another process may have created it since (issue #241).
                let exists = self.client.collection_exists(&self.collection).await;
                if !exists.unwrap_or(false) {
                    return Err(error).context("Failed to create Qdrant collection");
                }
                info!(
                    "Qdrant collection '{}' was created by another process",
                    self.collection
                );
            }
        } else {
            info!("Qdrant collection '{}' already exists", self.collection);
        }

        // Ensure Keyword payload index on 'repo_name' for fast multi-repo filtering
        info!(
            "Ensuring Keyword payload index on 'repo_name' for collection '{}'",
            self.collection
        );
        self.client
            .create_field_index(CreateFieldIndexCollectionBuilder::new(
                &self.collection,
                "repo_name",
                FieldType::Keyword,
            ))
            .await
            .context("Failed to create payload index on 'repo_name'")?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_utils::connect_test_qdrant;
    use super::{VectorConnectExt, client_builder};

    #[test]
    fn client_builder_skips_the_stdout_compatibility_check() {
        let builder = client_builder("http://localhost:6334");
        assert!(
            !builder.check_compatibility,
            "the qdrant-client version check prints to stdout and corrupts JSON output"
        );
        assert_eq!(builder.uri, "http://localhost:6334");
    }

    #[ignore = "requires the E2E Qdrant (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_vector_db_connection() {
        connect_test_qdrant("test_collection").await;
    }

    #[ignore = "requires the E2E Qdrant (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_vector_db_ensure_collection() {
        let vector_db = connect_test_qdrant("test_collection_ensure").await;

        let result = vector_db.ensure_collection().await;
        assert!(result.is_ok(), "Should be able to ensure collection exists");
    }

    #[ignore = "requires the E2E Qdrant (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn test_vector_db_ensure_collection_idempotent() {
        let vector_db = connect_test_qdrant("test_collection_idempotent").await;

        let result1 = vector_db.ensure_collection().await;
        assert!(result1.is_ok());

        // Second call should also succeed (idempotent)
        let result2 = vector_db.ensure_collection().await;
        assert!(result2.is_ok());
    }

    /// Issue #241: indexers starting together on a missing collection all use
    /// the one the first of them creates.
    #[ignore = "requires the E2E Qdrant (AGENTS.md, \"Ignored tests\")"]
    #[tokio::test]
    async fn a_collection_created_in_the_meantime_is_used() {
        let vector_db = connect_test_qdrant("test_collection_raced").await;
        for _ in 0..5 {
            let deleted = vector_db.client.delete_collection("test_collection_raced");
            deleted.await.expect("the collection");
            let created = tokio::join!(
                vector_db.ensure_collection(),
                vector_db.ensure_collection(),
                vector_db.ensure_collection(),
                vector_db.ensure_collection(),
            );
            for created in [created.0, created.1, created.2, created.3] {
                created.expect("a collection each can use");
            }
        }
    }
}
