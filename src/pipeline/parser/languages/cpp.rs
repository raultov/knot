//! C, C++ and Objective-C.
//!
//! Both are read by one parser: a header is of either language by what it
//! holds ([`text::is_cpp_header`]), and the C++ grammar reads nearly all of C.
//! Objective-C is read as C++ too ([`objc`]).

mod arguments;
mod conditionals;
mod declarations;
mod gaps;
mod macros;
pub(crate) mod objc;
mod references;
mod state;
#[cfg(test)]
mod tests;
mod text;
mod tokens;

use std::borrow::Cow;

use tree_sitter::Parser;

use crate::pipeline::parser::hidden::{HiddenAnnotation, ParsedFile};
use crate::pipeline::parser::lines::Lines;
use crate::pipeline::parser::utils::parse_source;

pub(crate) use declarations::{
    Declared, declared_function, declared_property, declared_type, has_internal_linkage,
    included_source, is_in_body, names_of, namespace_alias, namespace_path, typedef_type,
    untyped_parameters,
};
pub(crate) use references::{
    collect_all_references_cpp, extract_class_references_cpp, extract_import_scope_cpp,
    extract_macro_references_cpp, extract_reference_intents_cpp,
};
pub(crate) use text::is_cpp_header;

/// The syntax tree of a file of the language `lang_name`, one of these, and the
/// code missing in it ([`text::text_to_parse`]).
pub(crate) fn parse(
    parser: &mut Parser,
    source: &str,
    lang_name: &str,
) -> anyhow::Result<ParsedFile> {
    let is_objc = objc::is_objc(lang_name);
    let written = if is_objc {
        Cow::Owned(objc::as_cpp(source, lang_name == "objc"))
    } else {
        Cow::Borrowed(source)
    };
    let text = text::text_to_parse(&written, is_objc || lang_name == "cpp");
    let mut parsed = ParsedFile::from(parse_source(parser, &text.text)?);
    if let Some(directives) = text.directives {
        parsed.directives = Some(parse_source(parser, &directives)?);
    }
    if text.left_out.is_empty() {
        return Ok(parsed);
    }
    let lines = Lines::of(source.as_bytes());
    for found in text.left_out {
        let line = lines.line_of(found.bytes.start);
        let written = source
            .get(found.bytes.clone())
            .unwrap_or_default()
            .to_string();
        let on = parsed.hidden.entry(found.target).or_default();
        on.push(HiddenAnnotation {
            references: references::references_in(&written, found.bytes.start, line),
            text: written,
        });
    }
    Ok(parsed)
}
