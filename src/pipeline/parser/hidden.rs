//! What a file holds that its grammar cannot read: an annotation of Kotlin, a
//! macro of C. The grammar is given a text of the same length without it.

use std::collections::BTreeMap;

use tree_sitter::Tree;

use crate::models::ReferenceIntent;

/// The syntax tree of a file, and what is not in it.
pub(crate) struct ParsedFile {
    pub tree: Tree,
    pub hidden: HiddenAnnotations,
    /// The directives of C that are where its grammar knows none, as those of
    /// a file of their own.
    pub directives: Option<Tree>,
}

impl From<Tree> for ParsedFile {
    fn from(tree: Tree) -> Self {
        Self {
            tree,
            hidden: HiddenAnnotations::new(),
            directives: None,
        }
    }
}

/// An annotation or a macro missing in the tree of its file.
#[derive(Debug, Clone)]
pub(crate) struct HiddenAnnotation {
    pub text: String,
    /// The references it makes, each with the byte it is at.
    pub references: Vec<(ReferenceIntent, usize)>,
}

/// Those of a file, by where the declaration or the expression they are on
/// starts.
pub(crate) type HiddenAnnotations = BTreeMap<usize, Vec<HiddenAnnotation>>;
