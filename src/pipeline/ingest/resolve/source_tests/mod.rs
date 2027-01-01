//! The edges of small source trees: what a parser reads and the resolver
//! binds, for the cases neither shows alone.

mod cpp;
mod javascript;
mod jvm;
mod libraries;
mod locals;
mod long_names;
mod modules;
mod names;
mod objc;
mod objects;
mod passed;
mod projects;
mod python;
mod receivers;
mod rust;
mod rust_targets;
mod told;
mod varnish;

use super::test_utils::edges_of_repo;
use crate::models::RelationshipType;

/// The calls of `files` (path, content), as [`edges_of_repo`] gives them.
fn calls(files: &[(&str, &str)]) -> Vec<String> {
    edges_of_repo(files, &RelationshipType::Calls)
}
