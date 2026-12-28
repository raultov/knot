use crate::models::{EntityKind, ReferenceIntent};
use crate::pipeline::parser::declared_types::DeclaredTypes;
use crate::pipeline::parser::languages::javascript::Holder;
use crate::pipeline::parser::languages::{
    cpp, csharp, css, groovy, html, java, javascript, kotlin, markdown, python, rust, typescript,
};
use crate::pipeline::parser::utils::*;
use tree_sitter::Node;

use super::FileContext;

/// Detect whether a Kotlin `class_declaration` AST node is really a class, interface, or enum.
///
/// In tree-sitter-kotlin-ng v1.1.0, `class`, `interface`, and `enum class` declarations all use
/// the same `class_declaration` node type.
fn detect_kotlin_class_kind(node: Node<'_>) -> EntityKind {
    if kotlin::is_interface_declaration(node) {
        EntityKind::KotlinInterface
    } else if kotlin::is_enum_declaration(node) {
        EntityKind::KotlinEnum
    } else {
        EntityKind::KotlinClass
    }
}

#[derive(Default)]
pub(crate) struct CaptureState<'a> {
    pub name: Option<String>,
    pub kind: Option<EntityKind>,
    pub signature: Option<String>,
    /// C and C++: the namespaces and the classes it is in.
    pub scope: Option<String>,
    /// JavaScript: the function whose prototype has it.
    pub prototype: Option<String>,
    /// Whether it is an arrow function of an object: its `this` is that of
    /// the code around the object.
    pub has_outer_this: bool,
    pub start_line: usize,
    /// Byte of the name.
    pub start_byte: usize,
    pub entity_node: Option<Node<'a>>,
    /// The class of a declaration binding one (`const Repo = class {}`).
    pub class_node: Option<Node<'a>>,
    /// The node whose calls are among `reference_intents`: none for a class,
    /// whose fields may make some.
    pub calls_of: Option<Node<'a>>,
    pub reference_intents: Vec<ReferenceIntent>,
}

/// Immutable context shared by every capture handler: the tree-sitter node
/// that produced the capture, the file bytes, and the language being parsed.
struct CaptureCtx<'a> {
    node: Node<'a>,
    source_bytes: &'a [u8],
    lang_name: &'a str,
    types: &'a DeclaredTypes,
}

/// Dispatch call-reference extraction to the language handler shared by the
/// `method.name`, `function.name`, and `constant.name` capture arms.
/// The fallback is TypeScript: those captures only occur in TS/JS/Kotlin
/// grammars (Java uses `method.name`), so anything reaching the fallback is
/// TypeScript.
fn extract_call_reference_intents<'a>(
    node: Node<'a>,
    ctx: &CaptureCtx<'_>,
    state: &mut CaptureState<'a>,
) {
    state.calls_of = Some(node);
    let reference_intents = &mut state.reference_intents;
    let (source_bytes, types) = (ctx.source_bytes, ctx.types);
    match ctx.lang_name {
        "java" => {
            java::extract_reference_intents_java(node, source_bytes, types, reference_intents)
        }
        "javascript" => {
            javascript::extract_reference_intents_javascript(
                node,
                source_bytes,
                types,
                reference_intents,
            );
        }
        "kotlin" => {
            kotlin::extract_reference_intents_kotlin(node, source_bytes, types, reference_intents);
        }
        _ => {
            typescript::extract_reference_intents_typescript(
                node,
                source_bytes,
                types,
                reference_intents,
            );
        }
    }
}

/// Dispatches a single tree-sitter capture to the handler for its capture
/// family. Guard arms are order-sensitive: prefix families (`css.`, `dom.`,
/// ...) must be tested before the trailing ignore-list, which names captures
/// that some of those prefixes also match.
pub(crate) fn process_capture<'a>(
    cap_name: &str,
    text: String,
    node: Node<'a>,
    file: &'a FileContext<'_>,
    state: &mut CaptureState<'a>,
) {
    let ctx = CaptureCtx {
        node,
        source_bytes: file.source,
        lang_name: file.lang_name,
        types: &file.types,
    };

    let was_named = state.name.is_some();
    dispatch_capture(cap_name, text, &ctx, state);
    if !was_named && state.name.is_some() {
        state.start_byte = node.start_byte();
    }
}

fn dispatch_capture<'a>(
    cap_name: &str,
    text: String,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    let (node, source_bytes) = (ctx.node, ctx.source_bytes);
    match cap_name {
        "class.name" | "kotlin_class.name" | "interface.name" | "kotlin_interface.name" => {
            handle_class_captures(cap_name, &text, ctx, state);
        }
        "method.name" | "kotlin_method.name" => {
            handle_method_captures(cap_name, &text, ctx, state);
        }
        "kotlin_object.name" | "kotlin_companion.name" | "kotlin_property.name" => {
            handle_kotlin_decl_captures(cap_name, &text, ctx, state);
        }
        "kotlin_function.name" => handle_kotlin_function_capture(&text, ctx, state),
        "function.name" | "constant.name" => {
            handle_function_captures(cap_name, &text, ctx, state);
        }
        "function.declared" => {
            if find_parent_by_kind(node, "ambient_declaration").is_some() {
                state.name = Some(text);
                state.kind = Some(EntityKind::Function);
                state.start_line = node.start_position().row + 1;
                state.entity_node = node.parent();
            }
        }
        "function.value" | "class.value" => handle_bound_value(cap_name, ctx, state),
        "enum.name" => {
            state.name = Some(text);
            state.kind = Some(EntityKind::Enum);
            state.start_line = node.start_position().row + 1;
            state.entity_node = find_parent_by_kind(node, "enum_declaration");
        }
        "signature" if ctx.lang_name == "kotlin" => {
            state.signature = Some(kotlin::signature_with_extended_type(node, source_bytes));
        }
        "signature" | "python.signature" => {
            state.signature = Some(signature_text(node, source_bytes));
        }
        "type.reference" => {
            // Type annotations in signatures, variables, etc.
            state
                .reference_intents
                .push(ReferenceIntent::TypeReference {
                    type_name: text,
                    line: node.start_position().row + 1,
                });
        }
        // CSS/SCSS: Delegate to specialized handler
        name_or_intent
            if name_or_intent.starts_with("css.") || name_or_intent.starts_with("scss.") =>
        {
            handle_css_scss_capture(name_or_intent, &text, ctx, state);
        }
        // HTML: Delegate to specialized handler
        name_or_intent if name_or_intent.starts_with("html_") => {
            handle_html_capture(name_or_intent, &text, ctx, state);
        }
        // Rust: Handle Rust entity captures
        name_or_intent if name_or_intent.starts_with("rust.") => {
            handle_rust_capture(name_or_intent, &text, ctx, state);
        }
        // Python: Handle Python entity captures
        name_or_intent if name_or_intent.starts_with("python.") => {
            handle_python_capture(name_or_intent, &text, ctx, state);
        }
        // Markdown: Handle Markdown entity captures
        name_or_intent if name_or_intent.starts_with("markdown.") => {
            handle_markdown_capture(name_or_intent, &text, ctx, state);
        }
        // DOM/CSS references: Delegate to JavaScript handler
        name_or_intent
            if name_or_intent.starts_with("dom.") || name_or_intent.starts_with("css.class_") =>
        {
            handle_dom_css_ref_capture(name_or_intent, &text, ctx, state);
        }
        // Groovy: Handle Groovy entity captures (JVM-shared grammar with Java)
        name_or_intent if name_or_intent.starts_with("groovy.") => {
            handle_groovy_capture(name_or_intent, &text, ctx, state);
        }
        // C#: Handle C# entity captures (grammar-gap handling in the module)
        name_or_intent if name_or_intent.starts_with("csharp.") => {
            handle_csharp_capture(name_or_intent, ctx, state);
        }
        // C/C++ Entities
        name_or_intent
            if name_or_intent.starts_with("cpp_")
                || name_or_intent.starts_with("c_")
                || name_or_intent.starts_with("objc_")
                || name_or_intent.starts_with("preproc.") =>
        {
            handle_cpp_captures(name_or_intent, &text, ctx, state);
        }
        // Ignore unhandled captures
        "dom.receiver" | "dom.action" | "dom.method" | "css.receiver" | "css.classList"
        | "css.className" | "css.method" | "css.keyframe" | "script_src" | "stylesheet_href" => {
            // These captures are either metadata or handled in other passes
        }
        _ => {}
    }
}

/// Class and interface name captures shared by Java, TS/JS, and Kotlin
/// grammars. Kotlin reuses `class_declaration` for classes, interfaces, and
/// enums, so its kind is re-detected from its keywords.
fn handle_class_captures<'a>(
    cap_name: &str,
    text: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    match cap_name {
        "class.name" => {
            state.name = Some(text.to_string());
            state.kind = Some(EntityKind::Class);
            state.start_line = ctx.node.start_position().row + 1;
            // The nearest declaration: a Java record nested in a class must
            // not take the class's node.
            state.entity_node = find_parent_by_kind_any(
                ctx.node,
                &[
                    "class_declaration",
                    "abstract_class_declaration",
                    "record_declaration",
                ],
            );
        }
        "kotlin_class.name" => {
            state.name = Some(text.to_string());
            state.start_line = ctx.node.start_position().row + 1;
            let entity_node = find_parent_by_kind(ctx.node, "class_declaration");
            state.kind = entity_node.map(detect_kotlin_class_kind);
            state.entity_node = entity_node;
        }
        "interface.name" => {
            state.name = Some(text.to_string());
            state.kind = Some(EntityKind::Interface);
            state.start_line = ctx.node.start_position().row + 1;
            // A Java annotation type is an interface too (issue #161).
            state.entity_node = find_parent_by_kind_any(
                ctx.node,
                &["interface_declaration", "annotation_type_declaration"],
            );
        }
        "kotlin_interface.name" => {
            state.name = Some(text.to_string());
            state.kind = Some(EntityKind::KotlinInterface);
            state.start_line = ctx.node.start_position().row + 1;
            state.entity_node = find_parent_by_kind(ctx.node, "interface_declaration");
        }
        _ => {}
    }
}

/// Method name captures. `method.name` is shared by Java/TS/JS grammars and
/// pulls call and type-reference intents from the method body;
/// `kotlin_method.name` is the Kotlin-specific variant.
fn handle_method_captures<'a>(
    cap_name: &str,
    text: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    match cap_name {
        "method.name" => {
            state.name = Some(text.to_string());
            state.kind = Some(EntityKind::Method);
            state.start_line = ctx.node.start_position().row + 1;
            state.entity_node = find_parent_by_kind(ctx.node, "method_declaration")
                .or_else(|| find_parent_by_kind(ctx.node, "method_definition"))
                .or_else(|| find_parent_by_kind(ctx.node, "method_signature"))
                .or_else(|| find_parent_by_kind(ctx.node, "abstract_method_signature"));
            // For methods, extract reference intents from the method body
            if let Some(method_node) = state.entity_node {
                extract_call_reference_intents(method_node, ctx, state);

                // Extract type references from method signatures (parameters, return types)
                if ctx.lang_name == "java" {
                    extract_type_references(
                        method_node,
                        ctx.source_bytes,
                        &mut state.reference_intents,
                    );
                    // The method's annotations reference their types, so
                    // `knot callers CacheEvict` lists it (issue #161).
                    java::extract_annotation_references(
                        method_node,
                        ctx.source_bytes,
                        &mut state.reference_intents,
                    );
                } else if matches!(ctx.lang_name, "typescript" | "javascript") {
                    // Member decorators are siblings of the method in the
                    // class body, outside its node (issue #161).
                    for decorator in decorator_nodes(method_node) {
                        extract_identifiers_from_decorator(
                            decorator,
                            ctx.source_bytes,
                            &mut state.reference_intents,
                            decorator.start_position().row + 1,
                        );
                    }
                } else if ctx.lang_name == "kotlin" {
                    kotlin::extract_type_references(
                        method_node,
                        ctx.source_bytes,
                        ctx.types,
                        &mut state.reference_intents,
                    );
                }
            }
        }
        "kotlin_method.name" => {
            state.name = Some(text.to_string());
            state.kind = Some(EntityKind::KotlinMethod);
            state.start_line = ctx.node.start_position().row + 1;
            state.entity_node = find_parent_by_kind(ctx.node, "function_declaration");
            // For Kotlin methods, extract reference intents from the method body
            if let Some(method_node) = state.entity_node
                && ctx.lang_name == "kotlin"
            {
                extract_call_reference_intents(method_node, ctx, state);
            }
        }
        _ => {}
    }
}

/// Simple Kotlin declaration captures: objects, companion objects, and
/// properties. Only properties pull reference intents.
fn handle_kotlin_decl_captures<'a>(
    cap_name: &str,
    text: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    match cap_name {
        "kotlin_object.name" => {
            state.name = Some(text.to_string());
            state.kind = Some(EntityKind::KotlinObject);
            state.start_line = ctx.node.start_position().row + 1;
            state.entity_node = find_parent_by_kind(ctx.node, "object_declaration");
        }
        "kotlin_companion.name" => {
            state.name = Some(text.to_string());
            state.kind = Some(EntityKind::KotlinCompanionObject);
            state.start_line = ctx.node.start_position().row + 1;
            state.entity_node = find_parent_by_kind(ctx.node, "companion_object");
        }
        "kotlin_property.name" => {
            state.name = Some(text.to_string());
            state.kind = Some(EntityKind::KotlinProperty);
            state.start_line = ctx.node.start_position().row + 1;
            state.entity_node = find_parent_by_kind(ctx.node, "property_declaration");
            // The calls and the types of the property.
            if let Some(prop_node) = state.entity_node
                && ctx.lang_name == "kotlin"
            {
                extract_call_reference_intents(prop_node, ctx, state);
                kotlin::extract_type_references(
                    prop_node,
                    ctx.source_bytes,
                    ctx.types,
                    &mut state.reference_intents,
                );
            }
        }
        _ => {}
    }
}

/// `kotlin_function.name` capture. A Kotlin `function_declaration` enclosed
/// in a class/object/companion/interface is really a method; outside them, it
/// is a free function.
fn handle_kotlin_function_capture<'a>(
    text: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    state.name = Some(text.to_string());
    state.start_line = ctx.node.start_position().row + 1;
    state.entity_node = find_parent_by_kind(ctx.node, "function_declaration");

    // Determine if this function is actually a method (enclosed in a
    // class_declaration, object_declaration, companion_object, object_literal, or
    // interface_declaration).
    let is_method = state.entity_node.is_some_and(|n| {
        let mut current = n.parent();
        while let Some(p) = current {
            match p.kind() {
                "class_declaration"
                | "object_declaration"
                | "companion_object"
                | "object_literal"
                | "interface_declaration" => return true,
                _ => {}
            }
            current = p.parent();
        }
        false
    });

    state.kind = Some(if is_method {
        EntityKind::KotlinMethod
    } else {
        EntityKind::KotlinFunction
    });

    // For Kotlin methods/functions, extract reference intents from the function body
    if let Some(func_node) = state.entity_node
        && ctx.lang_name == "kotlin"
    {
        extract_call_reference_intents(func_node, ctx, state);
        kotlin::extract_type_references(
            func_node,
            ctx.source_bytes,
            ctx.types,
            &mut state.reference_intents,
        );
    }
}

/// A JavaScript or TypeScript function or class written as an expression,
/// under the name it is bound to: none otherwise.
fn handle_bound_value<'a>(cap_name: &str, ctx: &CaptureCtx<'a>, state: &mut CaptureState<'a>) {
    let Some(binding) = javascript::binding(ctx.node, ctx.source_bytes) else {
        return;
    };
    state.name = Some(binding.name);
    state.start_line = binding.line;
    state.entity_node = Some(binding.statement);
    if cap_name == "class.value" {
        state.kind = Some(EntityKind::Class);
        state.class_node = Some(ctx.node);
    } else {
        state.kind = Some(match &binding.holder {
            Holder::Scope => EntityKind::Function,
            Holder::Object | Holder::Prototype(_) => EntityKind::Method,
        });
        state.has_outer_this =
            binding.holder == Holder::Object && ctx.node.kind() == "arrow_function";
        if let Holder::Prototype(owner) = binding.holder {
            state.prototype = Some(owner);
        }
        state.signature = javascript::signature(ctx.node, ctx.source_bytes);
        extract_call_reference_intents(binding.statement, ctx, state);
    }
}

/// Free-function and constant captures shared by JS/TS grammars. Both pull
/// reference intents from the declaration/initializer node.
fn handle_function_captures<'a>(
    cap_name: &str,
    text: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    match cap_name {
        "function.name" => {
            state.name = Some(text.to_string());
            state.kind = Some(EntityKind::Function);
            state.start_line = ctx.node.start_position().row + 1;
            // The nearest declaration: a function declared in the body of
            // another one must not take its node.
            state.entity_node = find_parent_by_kind_any(
                ctx.node,
                &[
                    "function_declaration",
                    "generator_function_declaration",
                    "lexical_declaration",
                    "variable_declaration",
                    "export_statement",
                ],
            );
            // For functions, extract reference intents from the function body
            if let Some(func_node) = state.entity_node {
                extract_call_reference_intents(func_node, ctx, state);
            }
        }
        "constant.name" => {
            // The nearest declaration, too: a field of `const Store = class
            // { … }` is not the constant. A declarator, since a statement may
            // have several, each with its own value.
            let declaration = find_parent_by_kind_any(
                ctx.node,
                &[
                    "variable_declarator",
                    "field_declaration",
                    "public_field_definition",
                    "field_definition",
                ],
            );
            // A class is indexed as such, and so is a function: a TypeScript
            // one is a constant too.
            let is_class_or_function = declaration
                .filter(|declaration| declaration.kind() == "variable_declarator")
                .and_then(|declaration| declaration.child_by_field_name("value"))
                .is_some_and(|value| match ctx.lang_name {
                    "typescript" => value.kind() == "class",
                    _ => javascript::is_function_or_class(value),
                });
            let destructured = declaration
                .and_then(|declaration| declaration.child_by_field_name("name"))
                .filter(|name| matches!(name.kind(), "object_pattern" | "array_pattern"));
            let is_import = destructured.is_some()
                && declaration
                    .and_then(|declaration| declaration.child_by_field_name("value"))
                    .is_some_and(|value| javascript::is_module(value, ctx.source_bytes));
            if is_class_or_function || is_import {
                return;
            }
            state.name = Some(text.to_string());
            state.kind = Some(EntityKind::Constant);
            state.start_line = ctx.node.start_position().row + 1;
            state.entity_node = declaration;

            // Extract reference intents from constant initializers
            // This captures function calls inside const assignments like:
            //   const formattedItems = formatRegistryItems(registryItems)
            //   const config = await getMcpConfig(process.cwd())
            //   val result = someFunction()
            // Those of a value several names are read from are the first's.
            let is_other = destructured.is_some_and(|names| {
                javascript::first_name(names).is_none_or(|first| first != ctx.node)
            });
            if let Some(const_node) = state.entity_node.filter(|_| !is_other) {
                for part in javascript::own_parts(const_node, ctx.source_bytes) {
                    extract_call_reference_intents(part, ctx, state);
                }
                state.calls_of = Some(const_node);
            }
        }
        _ => {}
    }
}

fn promote_captured_entity<'a, F>(
    name_or_intent: &str,
    text: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
    handler: F,
) where
    F: FnOnce(&str, &str, Node<'a>) -> Option<(String, EntityKind, usize)>,
{
    if let Some((entity_name, entity_kind, entity_line)) = handler(name_or_intent, text, ctx.node) {
        state.name = Some(entity_name);
        state.kind = Some(entity_kind);
        state.start_line = entity_line;
        state.entity_node = Some(ctx.node);
    }
}

/// CSS/SCSS capture: delegates to the CSS handler and promotes its result to
/// an entity capture on the same node.
fn handle_css_scss_capture<'a>(
    name_or_intent: &str,
    text: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    promote_captured_entity(name_or_intent, text, ctx, state, css::handle_css_capture);
}

/// HTML capture: delegates to the HTML handler and promotes its result to an
/// entity capture on the same node.
fn handle_html_capture<'a>(
    name_or_intent: &str,
    text: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    promote_captured_entity(name_or_intent, text, ctx, state, html::handle_html_capture);
}

/// Rust entity capture (`rust.*`). Entity kinds that carry preceding doc
/// comments on the parent item re-anchor the entity node to that parent.
fn handle_rust_capture<'a>(
    name_or_intent: &str,
    text: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    if let Some((entity_name, entity_kind, entity_line)) =
        rust::handle_rust_capture(name_or_intent, text, ctx.node)
    {
        state.name = Some(entity_name);
        state.kind = Some(entity_kind);
        state.start_line = entity_line;

        // Rust captures point at the identifier (`function_item name:
        // (identifier)`), but preceding `///` doc comments are siblings of
        // the parent item, not of the identifier. Re-anchor every Rust
        // entity kind to its parent item so the docstring upward pass can
        // reach them (mirrors the Python handler); without this the
        // entity's embed text carries no docstring and semantic search
        // cannot find Rust definitions by behaviour.
        state.entity_node = ctx.node.parent().or(Some(ctx.node));
    }
}

/// Python entity capture (`python.*`). Callable kinds pull call intents from
/// the definition body; all kinds pull decorator intents, and classes pull
/// inheritance intents.
fn handle_python_capture<'a>(
    name_or_intent: &str,
    text: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    if let Some((entity_name, entity_kind, entity_line)) =
        python::handle_python_capture(name_or_intent, text, ctx.node)
    {
        state.name = Some(entity_name);
        state.kind = Some(entity_kind.clone());
        state.start_line = entity_line;
        // Use parent to get the full definition node for proper scope tracking
        // (captures always point to identifiers, not the full definition)
        state.entity_node = ctx.node.parent();

        // Extract call reference intents from Python function/method bodies
        let is_callable = matches!(
            entity_kind,
            EntityKind::PythonFunction | EntityKind::PythonMethod
        );
        #[expect(
            clippy::collapsible_if,
            reason = "separate guards aid readability when both conditions are semantically distinct"
        )]
        if is_callable {
            if let Some(entity_n) = state.entity_node {
                state.calls_of = Some(entity_n);
                python::extract_reference_intents_python(
                    entity_n,
                    ctx.source_bytes,
                    ctx.types,
                    &mut state.reference_intents,
                );
            }
        }

        // Phase 5: Extract decorators for ALL Python entities
        if let Some(entity_n) = state.entity_node {
            python::extract_decorator_intents_python(
                entity_n,
                ctx.source_bytes,
                ctx.types,
                &mut state.reference_intents,
            );
        }

        // Phase 5: Extract inheritance (EXTENDS) for Python classes
        if entity_kind == EntityKind::PythonClass
            && let Some(entity_n) = state.entity_node
        {
            python::extract_inheritance_intents_python(
                entity_n,
                ctx.source_bytes,
                &mut state.reference_intents,
            );
        }
    }
}

/// Markdown entity capture (`markdown.*`): delegates to the Markdown handler
/// and promotes its result to an entity capture on the same node.
fn handle_markdown_capture<'a>(
    name_or_intent: &str,
    text: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    if let Some((entity_name, entity_kind, entity_line)) =
        markdown::handle_markdown_capture(name_or_intent, text, ctx.node, ctx.source_bytes)
    {
        state.name = Some(entity_name);
        state.kind = Some(entity_kind);
        state.start_line = entity_line;
        state.entity_node = Some(ctx.node);
    }
}

/// DOM/CSS reference capture: converts `dom.*` and `css.class_*` captures
/// into JavaScript-side reference intents.
fn handle_dom_css_ref_capture<'a>(
    name_or_intent: &str,
    text: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    if let Some(intent) =
        javascript::handle_dom_css_capture(name_or_intent, text, ctx.node.start_position().row + 1)
    {
        state.reference_intents.push(intent);
    }
}

/// Groovy entity capture (`groovy.*`). The grammar is shared with Java, so
/// parent lookup mirrors the Java node kinds.
fn handle_groovy_capture<'a>(
    name_or_intent: &str,
    text: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    if let Some((entity_name, entity_kind, entity_line)) =
        groovy::handle_groovy_capture(name_or_intent, text, ctx.node)
    {
        state.name = Some(entity_name);
        state.kind = Some(entity_kind.clone());
        state.start_line = entity_line;
        // Find parent node using same patterns as Java (shared grammar)
        state.entity_node = match name_or_intent {
            n if n.contains("class") => find_parent_by_kind(ctx.node, "class_declaration"),
            n if n.contains("interface") => find_parent_by_kind(ctx.node, "interface_declaration"),
            n if n.contains("enum") => find_parent_by_kind(ctx.node, "enum_declaration"),
            n if n.contains("method") => find_parent_by_kind(ctx.node, "method_declaration")
                .or_else(|| find_parent_by_kind(ctx.node, "constructor_declaration")),
            _ => ctx.node.parent(),
        };
        // Groovy reference extraction is handled by ad-hoc `extract_method_calls`
        // in extract_entities_groovy_standard(), which uses innermost assignment.
        // Java's tree-sitter ref extraction is unreliable for Groovy because
        // tree-sitter-groovy misparses methods nested inside closures (e.g.,
        // `new AnAction() { @Override void actionPerformed(...) { ... } }`).
    }
}

/// C# entity capture (`csharp.*`). The signature capture rides along with the
/// name capture in the same match and does not introduce an entity; method
/// like kinds pull call + type-reference intents from their bodies.
fn handle_csharp_capture<'a>(
    name_or_intent: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    // Signature capture rides along with the name capture in the
    // same match; it does not introduce an entity.
    if name_or_intent == "csharp.signature" {
        state.signature = Some(csharp::signature_with_explicit_interface(
            ctx.node,
            ctx.source_bytes,
        ));
    } else if let Some(capture) =
        csharp::handle_csharp_capture(name_or_intent, ctx.node, ctx.source_bytes)
    {
        let csharp_kind = capture.kind.clone();
        state.name = Some(capture.name);
        state.kind = Some(capture.kind);
        state.start_line = capture.start_line;
        state.entity_node = Some(capture.entity_node);

        // Extract call + type-reference intents from method-like
        // bodies (constructor bodies included). Class-level
        // inheritance/attribute/type refs are handled in enrich.
        if matches!(
            csharp_kind,
            EntityKind::CSharpMethod
                | EntityKind::CSharpConstructor
                | EntityKind::CSharpLocalFunction
        ) {
            state.calls_of = Some(capture.entity_node);
            csharp::extract_reference_intents_csharp(
                capture.entity_node,
                ctx.source_bytes,
                ctx.types,
                &mut state.reference_intents,
            );
        }
    }
}

/// Records what a C or C++ file declares, as an entity of kind `kind`.
fn record_cpp<'a>(declared: cpp::Declared<'a>, kind: EntityKind, state: &mut CaptureState<'a>) {
    state.name = Some(declared.name);
    state.kind = Some(kind);
    state.scope = declared.scope;
    state.signature = declared.signature;
    state.start_line = declared.row + 1;
    state.entity_node = Some(declared.node);
}

/// The kind of a type defined by `specifier`.
fn cpp_type_kind(specifier: Node<'_>) -> EntityKind {
    match specifier.kind() {
        "class_specifier" => EntityKind::CppClass,
        "enum_specifier" => EntityKind::Enum,
        _ => EntityKind::CStruct,
    }
}

/// C/C++ captures: types, namespaces, functions and macros.
fn handle_cpp_captures<'a>(
    name_or_intent: &str,
    text: &str,
    ctx: &CaptureCtx<'a>,
    state: &mut CaptureState<'a>,
) {
    match name_or_intent {
        "cpp_type.name" | "cpp_class.name" | "c_struct.name" => {
            if let Some(mut declared) = cpp::declared_type(ctx.node, ctx.source_bytes) {
                let container = cpp::objc::container(declared.node, ctx.source_bytes);
                let kind = container.map(|container| {
                    declared.name = container.name;
                    container.kind
                });
                let kind = kind.unwrap_or_else(|| cpp_type_kind(declared.node));
                record_cpp(declared, kind, state);
            }
        }
        "cpp_typedef.name" => {
            if let Some((declared, type_node)) = cpp::typedef_type(ctx.node, ctx.source_bytes) {
                record_cpp(declared, cpp_type_kind(type_node), state);
                state.class_node = Some(type_node);
            }
        }
        "cpp_namespace.name" => {
            if let Some(declared) = cpp::declared_type(ctx.node, ctx.source_bytes) {
                record_cpp(declared, EntityKind::CppNamespace, state);
            }
        }
        "cpp_namespace_alias.name" => {
            if let Some(declared) = cpp::namespace_alias(ctx.node, ctx.source_bytes) {
                record_cpp(declared, EntityKind::CppNamespace, state);
            }
        }
        "objc_property" => {
            if let Some(property) = cpp::declared_property(ctx.node, ctx.source_bytes) {
                let written = property.node.child_by_field_name("type");
                record_cpp(property, EntityKind::ObjcProperty, state);
                for part in written.into_iter().chain([ctx.node]) {
                    cpp::extract_reference_intents_cpp(
                        part,
                        ctx.source_bytes,
                        ctx.lang_name,
                        ctx.types,
                        &mut state.reference_intents,
                    );
                }
            }
        }
        "cpp_method.name" | "cpp_method.qualified" | "c_function.name" | "objc_function.name" => {
            let function = cpp::declared_function(ctx.node, ctx.source_bytes);
            // A prototype of C is none.
            let is_c = name_or_intent == "c_function.name" || ctx.lang_name == "objc";
            let is_method = |function: &cpp::Declared<'_>| {
                let signature = function.signature.as_deref();
                signature.is_some_and(|signature| signature.starts_with(['-', '+']))
            };
            let is_recorded = |function: &cpp::Declared<'_>| {
                !is_c || function.node.kind() == "function_definition" || is_method(function)
            };
            if let Some(function) = function.filter(is_recorded) {
                let node = function.node;
                let kind = if is_method(&function) {
                    EntityKind::ObjcMethod
                } else if is_c {
                    EntityKind::CFunction
                } else {
                    EntityKind::CppMethod
                };
                record_cpp(function, kind, state);
                state.calls_of = Some(node);
                cpp::extract_reference_intents_cpp(
                    node,
                    ctx.source_bytes,
                    ctx.lang_name,
                    ctx.types,
                    &mut state.reference_intents,
                );
            }
        }
        "preproc.macro" => {
            state.name = Some(text.to_string());
            state.kind = Some(EntityKind::MacroDefinition);
            state.start_line = ctx.node.start_position().row + 1;
            // `#define LIMIT 10` or the function-like `#define SQUARE(x) …`
            // (issue #110).
            state.entity_node =
                find_parent_by_kind_any(ctx.node, &["preproc_def", "preproc_function_def"]);
            if let Some(definition) = state.entity_node {
                let references = &mut state.reference_intents;
                cpp::extract_macro_references_cpp(definition, ctx.source_bytes, references);
            }
        }
        _ => {}
    }
}
