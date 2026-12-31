//! Rust language support for entity extraction and reference intent collection.
//!
//! The parser reads each file by itself: what its names denote is told by its
//! own items and `use` declarations, as paths starting at the file, at its
//! crate or at another one. [`fqn`] then anchors them at the crate.
//!
//! Submodules group the pipeline by responsibility:
//!
//! | Submodule | Responsibility |
//! |-----------|----------------|
//! | [`capture`] | Tree-sitter capture name → entity mapping |
//! | [`text`] | The text of a node, `r#type` being the name `type` |
//! | [`items`] | The items of the file, what each one is declared in, what each scope imports |
//! | [`uses`] | What a `use` declaration binds |
//! | [`impls`] | The type an `impl` block is of |
//! | [`names`] | What a name denotes in a scope |
//! | [`references`] | The calls, types and macros each entity names |
//! | [`receivers`] | Types variables are declared with, for the calls made on them |
//! | [`calls`] | How a call is written, in the tree and in the body of a macro |
//! | [`facts`] | What a file writes for the calls of others: re-exports, FFI names, trait methods |
//! | [`fqn`]   | Paths of the file → FQNs anchored at its crate |

mod calls;
mod capture;
mod facts;
mod fqn;
mod impls;
mod items;
mod names;
mod receivers;
mod references;
mod text;
mod uses;
mod values;

pub(crate) use capture::handle_rust_capture;
pub(crate) use facts::USED_AS;
pub(crate) use fqn::{RustRepo, UNTOLD, qualify_rust_fqns};
pub(crate) use items::{Items, Placed};
pub(crate) use names::OR;
pub(crate) use references::collect_rust_references;
pub(crate) use uses::GLOB;

#[cfg(test)]
mod tests;
