//! Neo4j graph database client wrapper (via neo4rs).
//!
//! Responsibilities:
//! - Open and maintain an async Bolt connection pool to Neo4j.
//! - Delete all nodes/relationships associated with a repository path before
//!   a full re-index (prevents orphan nodes).
//! - Create entity nodes (:Method, :Class, :Interface, :Function).
//! - Create CALLS relationships between resolved entities.

mod connection;
mod declarations;
mod delete;
mod http_links;
mod incoming;
mod query;
mod query_repo;
mod query_subgraph;
mod supertypes;
mod trait_impls;
mod upsert;
mod utils;

// Public re-exports so `crate::db::graph::MatchTier` / `RootCandidate` /
// `rank_root_candidates` / `target_resolution_tiers` are addressable from
// the models and other modules.
pub use query::{
    DEFAULT_MAX_TARGETS, MAX_TARGETS_CEILING, MatchTier, RootCandidate, RootCoverage,
    rank_root_candidates, target_resolution_tiers,
};

use neo4rs::Graph;

/// Thin wrapper around the neo4rs async connection pool.
pub struct GraphDb {
    pub(crate) graph: Graph,
}

// Re-export traits so they're available with GraphDb imports
pub use connection::ConnectExt;
pub(crate) use connection::{MAX_RANGE_KEY_BYTES, MAX_TEXT_KEY_BYTES};
pub use declarations::{
    Declaration, DeclarationExt, DeclaringFile, RustFiles, StoredEdge, Supertype, Supertypes,
};
pub(crate) use declarations::{Placed, ToldTypes, with_owners};
pub use delete::DeleteExt;
pub use http_links::{
    HttpClientCallRow, HttpEndpointRow, HttpLinkExt, HttpLinkInputs, RelinkSummary, RepoHttpFacts,
};
pub use incoming::{IncomingEdge, IncomingEdgeExt, RestoredEdges};
pub use query::{QueryExt, ReferenceOptions};
pub(crate) use query::{ensure_scope_is_named, retain_allowed_rows};
pub use query_repo::{
    BuildDependencyRow, BuiltArtifact, ProjectIdentityRow, RepoDependency, RepoIdentity,
    RepoQueryExt,
};
pub use query_subgraph::SubgraphQueryExt;
pub use supertypes::{OutsideDeclaration, SupertypeContextExt};
pub use trait_impls::{RustTypeRow, TraitImplExt, TraitImplInputs};
pub use upsert::{
    DeclaredSupertypes, EntityMappings, Member, RELATIONSHIP_CHUNK_SIZE, RelationshipChunk,
    RustFile, RustType, StoredEntity, UpsertExt,
};

#[cfg(test)]
pub(crate) mod test_utils {
    use super::{ConnectExt, GraphDb};
    use crate::models::{EmbeddedEntity, EntityKind, ParsedEntity};
    use uuid::Uuid;

    /// The Neo4j of the ignored tests, started by `tests/e2e_db.sh`.
    /// `KNOT_NEO4J_*` are not read: in a configured shell they name the
    /// developer's own index, and some of these tests write (issue #196).
    pub async fn connect_test_db() -> GraphDb {
        let uri = test_setting("KNOT_TEST_NEO4J_URI");
        let user = std::env::var("KNOT_TEST_NEO4J_USER").unwrap_or_else(|_| "neo4j".to_string());
        let password = test_setting("KNOT_TEST_NEO4J_PASSWORD");
        GraphDb::connect(&uri, &user, &password)
            .await
            .expect("Failed to connect to the test Neo4j")
    }

    /// What the names of the repositories of [`write_allowed_repos_graph`]
    /// start with.
    pub const ALLOWED_REPOS_PREFIX: &str = "allowed-repos-test-";

    async fn run_on_allowed_repos_graph(graph_db: &GraphDb, cypher: &str) {
        graph_db
            .graph
            .run(neo4rs::query(cypher).param("prefix", ALLOWED_REPOS_PREFIX))
            .await
            .expect("the test graph is written");
    }

    pub async fn wipe_allowed_repos_graph(graph_db: &GraphDb) {
        let wipe = "MATCH (n) WHERE (n:Entity AND n.repo_name STARTS WITH $prefix)
                       OR (n:Repository AND n.name STARTS WITH $prefix) DETACH DELETE n";
        run_on_allowed_repos_graph(graph_db, wipe).await;
    }

    /// `app` and `gone` call `Token.verify` of `lib`, on which both depend.
    /// `app` depends on `other` too, and calls its `Token.verify` and the
    /// override `gone` has of that of `lib`.
    pub async fn write_allowed_repos_graph(graph_db: &GraphDb) {
        wipe_allowed_repos_graph(graph_db).await;
        let nodes = "UNWIND [['app', 'App.login'], ['gone', 'Gone.audit'], ['gone', 'Gone.verify'],
                             ['lib', 'Token.verify'], ['other', 'Token.verify']] AS row
             MERGE (:Repository {name: $prefix + row[0]})
             CREATE (:Entity {uuid: $prefix + row[0] + '.' + row[1], fqn: row[0] + '.' + row[1],
                 name: split(row[1], '.')[1], kind: 'method', file_path: 'T.java',
                 start_line: 1, repo_name: $prefix + row[0]})";
        run_on_allowed_repos_graph(graph_db, nodes).await;
        for (label, key, from, edge, to) in [
            ("Repository", "name", "app", "DEPENDS_ON", "lib"),
            ("Repository", "name", "app", "DEPENDS_ON", "other"),
            ("Repository", "name", "gone", "DEPENDS_ON", "lib"),
            (
                "Entity",
                "uuid",
                "app.App.login",
                "CALLS",
                "lib.Token.verify",
            ),
            (
                "Entity",
                "uuid",
                "app.App.login",
                "CALLS",
                "other.Token.verify",
            ),
            (
                "Entity",
                "uuid",
                "app.App.login",
                "CALLS",
                "gone.Gone.verify",
            ),
            (
                "Entity",
                "uuid",
                "gone.Gone.audit",
                "CALLS",
                "lib.Token.verify",
            ),
            (
                "Entity",
                "uuid",
                "gone.Gone.verify",
                "OVERRIDES",
                "lib.Token.verify",
            ),
        ] {
            let link = format!(
                "MATCH (a:{label} {{{key}: $prefix + '{from}'}}), (b:{label} {{{key}: $prefix + '{to}'}})
                 CREATE (a)-[:{edge}]->(b)"
            );
            run_on_allowed_repos_graph(graph_db, &link).await;
        }
    }

    /// The environment variable `name`, which must be set: a default address
    /// may be that of another project's databases.
    pub fn test_setting(name: &str) -> String {
        std::env::var(name).unwrap_or_else(|_| {
            panic!("{name} is not set: run `eval \"$(./tests/e2e_db.sh up)\"` first")
        })
    }

    /// Helper function to create a test entity with realistic data
    pub fn create_test_entity(name: &str, kind: EntityKind, uuid: Uuid) -> ParsedEntity {
        ParsedEntity {
            uuid,
            name: name.to_string(),
            kind,
            fqn: format!("com.example.test.{}", name),
            signature: Some("public void test()".to_string()),
            docstring: Some("Test entity for unit testing".to_string()),
            inline_comments: vec!["Test comment".to_string()],
            decorators: vec!["@Test".to_string()],
            language: "java".to_string(),
            file_path: "/test/path/Test.java".to_string(),
            start_line: 10,
            end_line: 20,
            scope_lines: None,
            enclosing_class: Some("TestClass".to_string()),
            repo_name: "test-repo".to_string(),
            reference_intents: vec![],
            calls: vec![],
            relationships: vec![],
            embed_text: "test entity content".to_string(),
            rust_attributes: None,
            impl_trait: None,
            impl_target: None,
            trait_impls: None,
            internal_linkage: false,
            included_sources: vec![],
            rust_file: Default::default(),
            generics: None,
            lifetimes: None,
            alias_module_path: None,
            original_export_name: None,
            enclosing_class_fqn: None,
            object_types: Default::default(),
            default_export: None,
            given_names: vec![],
            value_types: vec![],
            is_test_context: false,
            import_scope: None,
        }
    }

    /// Helper function to create an embedded test entity
    pub fn create_embedded_test_entity(name: &str, kind: EntityKind) -> EmbeddedEntity {
        let uuid = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, name.as_bytes());
        EmbeddedEntity {
            entity: create_test_entity(name, kind, uuid),
            vector: vec![0.1; 384], // 384-dimensional vector with all 0.1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_utils::*;
    use crate::models::EntityKind;
    use uuid::Uuid;

    #[test]
    fn test_entity_kind_display() {
        let kind = EntityKind::Class;
        assert_eq!(kind.to_string(), "class");

        let kind = EntityKind::Method;
        assert_eq!(kind.to_string(), "method");

        let kind = EntityKind::Function;
        assert_eq!(kind.to_string(), "function");
    }

    #[test]
    fn test_create_test_entity() {
        let uuid = Uuid::new_v4();
        let entity = create_test_entity("TestMethod", EntityKind::Method, uuid);

        assert_eq!(entity.name, "TestMethod");
        assert_eq!(entity.kind, EntityKind::Method);
        assert_eq!(entity.uuid, uuid);
        assert_eq!(entity.language, "java");
        assert_eq!(entity.repo_name, "test-repo");
    }

    #[test]
    fn test_create_embedded_test_entity() {
        let embedded = create_embedded_test_entity("TestClass", EntityKind::Class);

        assert_eq!(embedded.entity.name, "TestClass");
        assert_eq!(embedded.entity.kind, EntityKind::Class);
        assert_eq!(embedded.vector.len(), 384);
        assert!(embedded.vector.iter().all(|&v| (v - 0.1).abs() < 1e-6));
    }

    #[test]
    fn test_multiple_test_entities() {
        let entity1 = create_embedded_test_entity("Service1", EntityKind::Class);
        let entity2 = create_embedded_test_entity("Service2", EntityKind::Class);

        assert_ne!(entity1.entity.uuid, entity2.entity.uuid);
        assert_ne!(entity1.entity.fqn, entity2.entity.fqn);
    }

    #[test]
    fn test_entity_with_relationships() {
        let uuid1 = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, b"entity1");
        let uuid2 = Uuid::new_v5(&crate::models::NAMESPACE_KNOT, b"entity2");

        let mut entity = create_test_entity("Caller", EntityKind::Method, uuid1);
        entity
            .relationships
            .push((uuid2, crate::models::RelationshipType::Calls));

        assert_eq!(entity.relationships.len(), 1);
        assert_eq!(entity.relationships[0].0, uuid2);
        assert_eq!(
            entity.relationships[0].1,
            crate::models::RelationshipType::Calls
        );
    }
}
