//! Core data models shared across all pipeline stages.
//!
//! Every extracted entity receives a deterministic UUID v5 that acts as the primary key
//! bridging Qdrant (vector store) and Neo4j (graph store).
//!
//! UUIDs are deterministic (derived from repo_name + file_path + fqn) to enable
//! incremental indexing without breaking graph relationships.

mod cli_args;
mod entity;
mod imports;
mod language_family;
mod relationship;
mod repo_scope;
mod rust_file;
mod subgraph;
pub(crate) mod value_types;

pub use cli_args::{Cli, Commands};
pub(crate) use entity::EntityIdentity;
pub use entity::{
    EmbeddedEntity, EntityKind, NAMESPACE_KNOT, ObjectTypes, ParsedEntity, ResolutionEntity,
};
pub use imports::ImportScope;
pub(crate) use imports::{OF_FUNCTION, as_declared};
pub use language_family::LanguageFamily;
pub use relationship::{
    ATTRIBUTE_RECEIVER, BUILTIN_RECEIVER, CREATION_RECEIVER, CallIntent, DECORATOR_RECEIVER,
    GLOBAL_RECEIVER, IMPLICIT_OBJECT_RECEIVER, MACRO_RECEIVER, OBJECT_RECEIVER, ReferenceIntent,
    RelationshipType, UNKNOWN_RECEIVER, VMOD_RECEIVER,
};
pub use repo_scope::RepoScope;
pub use rust_file::RustFileFacts;
pub use subgraph::{
    RootCandidateLite, RootResolution, SubgraphDirection, SubgraphEdge, SubgraphNode,
    SubgraphQueryOptions, SubgraphResult,
};
