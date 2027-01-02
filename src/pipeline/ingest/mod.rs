//! Stage 5 — Ingest: dual-write to Qdrant (vector) and Neo4j (graph).
//!
//! Both writes are issued concurrently via `tokio::try_join!` to avoid
//! bottlenecking on either database. The two stores are kept in sync
//! through the shared UUID that every entity carries.

mod batch;
mod resolve;

pub use batch::ingest_batch;
pub(crate) use resolve::calls::types_named_after;
pub(crate) use resolve::cross_repo::{
    find_declaring_consumers, find_own_dependencies, resolve_declared_dependencies,
};
pub(crate) use resolve::module_paths::{
    IMPORTED_AS, NpmPackage, PACKAGE_ENTRY, imported_package, is_below, relative_module,
};
pub(crate) use resolve::overrides::{
    AddressMatch, extended_type, overload_params, params_address, same_parameter_types,
};
pub(crate) use resolve::projects::Projects;
pub(crate) use resolve::python_modules::relative_start;
pub(crate) use resolve::rust_paths::{Reexports, WrittenPath, crate_of, simple_name};
pub(crate) use resolve::rust_targets::{
    CompiledFile, CompiledFiles, RootsOfFiles, Targets, package_of, roots_of_files,
};
pub use resolve::{
    RunMetrics, link_cross_repo_dependencies, link_http_calls, link_http_calls_if_facts_changed,
    link_trait_impls, print_run_summary, resolve_and_save_relationships,
    resolve_and_save_relationships_with_progress, resolve_reference_intents,
    resolve_reference_intents_with_context,
};
pub(crate) use resolve::{
    is_associated_function, resolve_relationships, save_relationships, scope_of,
};
