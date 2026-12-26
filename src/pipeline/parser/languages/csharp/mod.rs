//! C# language support (`.cs`).
//!
//! Entity extraction is query-driven (`queries/csharp.scm`) via the shared
//! extractor; this module provides the C#-specific logic the generic
//! pipeline cannot express:
//!
//! - [`capture`] — capture routing for grammar gaps (`field_declaration`
//!   has no `name` field, `record_declaration` covers both record flavors,
//!   indexer/operator declarations have no name at all).
//! - [`fqn`] — FQN construction: file-scoped namespace pre-pass plus an
//!   ancestor walk over block namespaces and containing types
//!   (`<namespace>.<Outer>.<Nested>.<member>`, plan §3.2).
//! - [`refs`] — reference intents: call/collection with receiver-type
//!   substitution, the `base_list` EXTENDS/IMPLEMENTS heuristic (plan §3.3),
//!   and attribute references.
//! - [`named`] — which names of a file are those of types.
//!
//! FQN shape: `MyApp.Services.UserService.GetUserAsync` — dot-joined,
//! namespace first, then containing types outermost-first, then the member.

mod capture;
mod fqn;
mod named;
#[cfg(test)]
mod tests;

pub(crate) mod refs;

pub(crate) use capture::{handle_csharp_capture, signature_with_explicit_interface};
pub(crate) use fqn::{
    build_csharp_fqn_prefix, extract_file_scoped_namespace, extract_import_scope,
    innermost_enclosing_type,
};
pub(crate) use refs::{
    collect_all_reference_intents_csharp, extract_attribute_references,
    extract_class_inheritance_csharp, extract_reference_intents_csharp,
    extract_type_references_csharp,
};
