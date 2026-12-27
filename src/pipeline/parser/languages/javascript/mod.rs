//! JavaScript language support (`.js`, `.mjs`, `.cjs`, `.jsx`).
//!
//! Entity extraction is query-driven via the shared extractor; this module
//! provides the JavaScript-specific reference-intent logic. TypeScript
//! ([`super::typescript`]) reuses several of these extractors, so the shared
//! API is re-exported `pub(crate)` from here.
//!
//! Submodules group the pipeline by responsibility:
//!
//! | Submodule       | Responsibility |
//! |-----------------|----------------|
//! | [`refs`]        | Call / new-expression / JSX / callback reference intents, enum-static member usages, reserved keywords |
//! | [`imports`]     | Module-system intents: `import` clauses, `require` destructuring, `module.exports` targets |
//! | [`modules`]     | The names a module imports, and those it exports without declaring them |
//! | [`objects`]     | The members of objects under another name than that of what they are |
//! | [`parts`]       | What objects and prototypes are made of |
//! | [`jsx`]         | JSX component invocations and `id` / `className` attribute extraction for cross-language search |
//! | [`bindings`]    | The names of the functions and classes written as expressions |
//! | [`inheritance`] | Class `extends` heritage extraction |
//! | [`dom_css`]     | `dom.element_id` / `css.class_name` capture handling |

mod bindings;
mod dom_css;
mod imports;
mod inheritance;
mod jsx;
mod modules;
mod objects;
mod parts;
mod refs;

#[cfg(test)]
mod tests;

pub(crate) use bindings::{Holder, binding, first_name, is_function_or_class, signature};
pub(crate) use dom_css::{collect_dom_css_references, handle_dom_css_capture};
pub(crate) use imports::{
    collect_import_intents_javascript, collect_require_destructure_intents,
    scan_module_exports_target,
};
pub(crate) use inheritance::{extract_class_inheritance_js, parent_types};
pub(crate) use jsx::{extract_jsx_component_invocation, extract_jsx_html_attributes};
pub(crate) use modules::{DEFAULT_EXPORT, ModuleName, ModuleNames, WHOLE_MODULE, is_module};
pub(crate) use objects::{member_around, own_parts, renamed_members};
pub(crate) use parts::{ANY_PART, PARTS, parts, undeclared, written};
pub(crate) use refs::{
    collect_all_reference_intents_javascript, extract_call_intents_javascript,
    extract_enum_usages_javascript, extract_member_accesses_javascript,
    extract_reference_intents_javascript, extract_single_call_intent_javascript, passed_member,
};

// Test-only consumers (unit-test helpers); cfg(test) keeps the lib profile
// free of unused-import warnings.
#[cfg(test)]
pub(crate) use jsx::extract_jsx_attributes;
#[cfg(test)]
pub(crate) use refs::is_reserved_keyword;
