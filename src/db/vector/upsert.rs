use anyhow::Context;
use anyhow::Result;
use qdrant_client::Payload;
use qdrant_client::qdrant::{PointStruct, UpsertPointsBuilder};
use tracing::debug;

use super::{VectorDb, utils};
use crate::models::EmbeddedEntity;
use crate::utils::identifiers::identifier_tokens;

/// Extension trait for upsert and write operations.
#[expect(
    async_fn_in_trait,
    reason = "async trait method is required for the db interfaces"
)]
pub trait VectorUpsertExt {
    async fn upsert(&self, entities: &[EmbeddedEntity]) -> Result<()>;
}

impl VectorUpsertExt for VectorDb {
    /// Upsert a batch of [`EmbeddedEntity`] records into Qdrant.
    async fn upsert(&self, entities: &[EmbeddedEntity]) -> Result<()> {
        if entities.is_empty() {
            return Ok(());
        }

        let points: Vec<PointStruct> = entities
            .iter()
            .map(|e| {
                let mut payload = Payload::new();
                payload.insert("uuid", e.entity.uuid.to_string());
                payload.insert("name", e.entity.name.clone());
                // Lowercase tokens of the identifier so token-level lexical
                // probes can match entities the query text shares words with
                // without knowing the identifier's exact spelling.
                payload.insert("name_tokens", identifier_tokens(&e.entity.name));
                payload.insert("kind", e.entity.kind.to_string());
                payload.insert("language", e.entity.language.clone());
                payload.insert("repo_name", e.entity.repo_name.clone());
                payload.insert("file_path", e.entity.file_path.clone());
                payload.insert("start_line", e.entity.start_line as i64);
                // Persist the parsed `#[cfg(test)]` context so the ranker
                // can penalize test helpers living inside production files
                // (a path-only test check keeps their CALLABLE_BOOST).
                payload.insert("is_test_context", e.entity.is_test_context);
                if let Some(sig) = &e.entity.signature {
                    payload.insert("signature", sig.clone());
                }
                if let Some(doc) = &e.entity.docstring {
                    payload.insert("docstring", doc.clone());
                }

                // Fold 128-bit UUID into a 64-bit Qdrant point ID via XOR.
                let id = utils::uuid_to_point_id(e.entity.uuid);
                PointStruct::new(id, e.vector.clone(), payload)
            })
            .collect();

        self.client
            .upsert_points(UpsertPointsBuilder::new(&self.collection, points))
            .await
            .context("Failed to upsert points into Qdrant")?;

        debug!(
            "[{}] Upserted {} vectors into Qdrant",
            entities[0].entity.repo_name,
            entities.len()
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::vector::connection::VectorConnectExt;
    use crate::db::vector::test_utils::create_embedded_entity;
    use crate::models::EntityKind;

    #[ignore = "requires local Qdrant instance running on http://localhost:6334"]
    #[tokio::test]
    async fn test_upsert_entities() {
        let vector_db = VectorDb::connect("http://localhost:6334", "test_collection_upsert", 384)
            .await
            .expect("Failed to connect to Qdrant");

        let entities = vec![
            create_embedded_entity("UpsertEntity1", EntityKind::Class, 0.1),
            create_embedded_entity("UpsertEntity2", EntityKind::Method, 0.2),
        ];

        let result = vector_db.upsert(&entities).await;
        assert!(result.is_ok());
    }

    #[ignore = "requires local Qdrant instance running on http://localhost:6334"]
    #[tokio::test]
    async fn test_upsert_entities_empty() {
        let vector_db =
            VectorDb::connect("http://localhost:6334", "test_collection_upsert_empty", 384)
                .await
                .expect("Failed to connect to Qdrant");

        let result = vector_db.upsert(&[]).await;
        // Should return Ok immediately without inserting anything
        assert!(result.is_ok());
    }

    #[ignore = "requires local Qdrant instance running on http://localhost:6334"]
    #[tokio::test]
    async fn test_upsert_single_entity() {
        let vector_db = VectorDb::connect(
            "http://localhost:6334",
            "test_collection_upsert_single",
            384,
        )
        .await
        .expect("Failed to connect to Qdrant");

        let entity = vec![create_embedded_entity(
            "SingleEntity",
            EntityKind::Class,
            0.5,
        )];

        let result = vector_db.upsert(&entity).await;
        assert!(result.is_ok());
    }
}
