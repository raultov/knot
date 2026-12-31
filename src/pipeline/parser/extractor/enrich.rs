use crate::models::{EntityKind, ParsedEntity, ReferenceIntent};
use crate::pipeline::parser::comments::{extract_comments, extract_decorators};
use crate::pipeline::parser::context::{class_around, compute_fqn_and_context};
use crate::pipeline::parser::declared_types::DeclaredTypes;
use crate::pipeline::parser::languages::{
    cpp, csharp, java, javascript, kotlin, markdown, python, rust, typescript,
};
use crate::pipeline::parser::orphans::Covered;
use crate::pipeline::parser::utils::{
    extract_decorator_references, extract_type_references, last_line,
};
use tree_sitter::Node;

use super::FileContext;
use super::captures::CaptureState;

/// `true` for every `CSharp*` entity kind — the gate for the C# FQN prefix
/// branch below.
fn is_csharp_kind(kind: &EntityKind) -> bool {
    matches!(
        kind,
        EntityKind::CSharpClass
            | EntityKind::CSharpInterface
            | EntityKind::CSharpStruct
            | EntityKind::CSharpRecord
            | EntityKind::CSharpEnum
            | EntityKind::CSharpMethod
            | EntityKind::CSharpConstructor
            | EntityKind::CSharpProperty
            | EntityKind::CSharpField
            | EntityKind::CSharpConstant
            | EntityKind::CSharpDelegate
            | EntityKind::CSharpEvent
            | EntityKind::CSharpIndexer
            | EntityKind::CSharpOperator
            | EntityKind::CSharpNamespace
            | EntityKind::CSharpLocalFunction
    )
}

/// Whether an entity of this kind is declared with the types it extends or
/// implements. A TypeScript enum has the kind of a Java one, which alone
/// implements interfaces (issue #220).
fn has_supertypes(kind: &EntityKind, lang_name: &str) -> bool {
    match kind {
        EntityKind::Enum => lang_name == "java",
        _ => matches!(
            kind,
            EntityKind::Class
                | EntityKind::Interface
                | EntityKind::KotlinClass
                | EntityKind::KotlinInterface
                | EntityKind::KotlinObject
                | EntityKind::KotlinEnum
                | EntityKind::CSharpClass
                | EntityKind::CSharpInterface
                | EntityKind::CSharpStruct
                | EntityKind::CSharpRecord
                | EntityKind::CSharpEnum
                | EntityKind::CppClass
                | EntityKind::CStruct
                | EntityKind::ObjcClass
                | EntityKind::ObjcProtocol
                | EntityKind::ObjcCategory
        ),
    }
}

/// Makes the entity one match of a query found, `state` being what its
/// captures gave.
pub(crate) fn enrich_and_create_entity(
    state: &mut CaptureState<'_>,
    file: &FileContext<'_>,
    entities: &mut Vec<ParsedEntity>,
    covered: &mut Covered,
) {
    let (Some(name), Some(kind)) = (state.name.take(), state.kind.take()) else {
        return;
    };
    let node = state.entity_node.take();
    let (source, lang_name) = (file.source, file.lang_name);
    if is_function_local_variable(file, &kind, node) {
        return;
    }
    let (docstring, inline_comments) = match node {
        Some(node) => extract_comments(node, source, lang_name, &kind),
        None => (None, Vec::new()),
    };
    let mut decorators = extract_entity_decorators(node, source, lang_name);
    let mut references = std::mem::take(&mut state.reference_intents);
    if let Some(hidden) = node.and_then(|node| file.hidden.get(&node.start_byte())) {
        decorators.splice(..0, hidden.iter().map(|annotation| annotation.text.clone()));
        let of_hidden = hidden.iter().flat_map(|annotation| &annotation.references);
        references.extend(of_hidden.map(|(reference, _)| reference.clone()));
    }

    let identity = Identity::of(name, kind, node, state, file);
    // For classes, also extract extends/implements from AST
    if has_supertypes(&identity.kind, lang_name)
        && let Some(class_node) = state.class_node.take().or(node)
    {
        extract_class_inheritance(lang_name, class_node, source, &file.types, &mut references);
    }

    let mut entity = ParsedEntity::new(
        identity.name,
        identity.kind,
        identity.fqn,
        state.signature.take(),
        docstring,
        lang_name,
        file.file_path,
        state.start_line,
        node.map_or(state.start_line, last_line),
        identity.enclosing_class,
        file.repo_name,
    );
    entity.reference_intents = references;
    entity.inline_comments = inline_comments;
    entity.decorators = decorators;
    // C#: persist the FQN of the enclosing scope (namespace + containing
    // types) so the CONTAINS auto-link in Neo4j can match by FQN instead
    // of by bare name (mirrors the Rust post-pass).
    entity.enclosing_class_fqn = identity.enclosing_class_fqn;
    let bytes = node.map(|node| node.byte_range());
    entity.object_types = file.types.object_types(state.start_byte, bytes.as_ref());
    entity.internal_linkage = identity.internal_linkage;
    entity.is_test_context = identity.is_test_context;
    entity.scope_lines = identity.scope_lines;

    // Extract text below header/document entity for each markdown entity
    set_markdown_embed_text(&mut entity, lang_name, node, source);

    // The types named in a namespace are those of what it holds.
    let is_namespace = entity.kind == EntityKind::CppNamespace;
    covered.add(node.filter(|_| !is_namespace), state.calls_of.take());
    entities.push(entity);
}

/// What tells an entity from the others, and who can call it.
struct Identity {
    name: String,
    kind: EntityKind,
    fqn: String,
    enclosing_class: Option<String>,
    enclosing_class_fqn: Option<String>,
    internal_linkage: bool,
    is_test_context: bool,
    scope_lines: Option<(usize, usize)>,
}

impl Identity {
    /// That of the entity `name` declared by `node`, from the types around it
    /// and what its language qualifies it with: a package of Java, a namespace
    /// of C++, a module of Rust.
    fn of(
        name: String,
        kind: EntityKind,
        node: Option<Node<'_>>,
        state: &mut CaptureState<'_>,
        file: &FileContext<'_>,
    ) -> Self {
        let scope = node
            .filter(|_| is_seen_in_its_block(&kind))
            .and_then(|node| file.types.local_scope(&name, node.start_byte()));
        // One of a method is no member of its class.
        let is_variable = scope.is_some() && kind == EntityKind::PythonConstant;
        let classes = if is_variable { &[] } else { &file.classes[..] };
        let (fqn, enclosing_class) =
            compute_fqn_and_context(&name, &kind, state.start_byte, classes);
        let mut fqns = FqnEnrichment {
            name: &name,
            kind: &kind,
            node,
            source_bytes: file.source,
            lang_name: file.lang_name,
            package_prefix: &file.package,
            fqn,
            enclosing_class,
            enclosing_class_fqn: None,
        };
        if let Some(owner) = state.prototype.take() {
            fqns.fqn = format!("{owner}.{name}");
            fqns.enclosing_class = Some(owner);
        }
        if std::mem::take(&mut state.has_outer_this) {
            fqns.enclosing_class_fqn = class_around(state.start_byte, &file.classes);
        }
        fqns.apply_java_package();
        fqns.apply_kotlin_package();
        fqns.apply_cpp_scope(state.scope.take());
        fqns.apply_csharp_scope();
        let markdown_name = fqns.apply_markdown_identity(file.repo_name, file.file_path);
        let FqnEnrichment {
            fqn,
            enclosing_class,
            enclosing_class_fqn,
            ..
        } = fqns;
        let is_of_c = matches!(kind, EntityKind::CppMethod | EntityKind::CFunction);
        let identity = Self {
            internal_linkage: is_of_c
                && node.is_some_and(|node| {
                    cpp::has_internal_linkage(node, file.source, file.file_path)
                }),
            name: markdown_name.unwrap_or(name),
            kind,
            fqn,
            enclosing_class,
            enclosing_class_fqn,
            is_test_context: false,
            scope_lines: scope.map(|bytes| file.lines.around(bytes)),
        };
        let placed = file
            .rust_items
            .as_ref()
            .and_then(|items| items.placed(state.start_byte));
        match placed {
            Some(placed) => identity.of_rust(placed),
            None => identity,
        }
    }

    /// The one of an item of Rust, `placed` in the modules of its file.
    fn of_rust(self, placed: rust::Placed) -> Self {
        let is_function = self.kind == EntityKind::RustFunction;
        let identity = Self {
            name: placed.name,
            fqn: placed.fqn,
            is_test_context: placed.is_test,
            internal_linkage: is_function && placed.is_private,
            ..self
        };
        let Some((name, type_fqn)) = placed.enclosing_type else {
            return identity;
        };
        Self {
            kind: if is_function {
                EntityKind::RustMethod
            } else {
                identity.kind
            },
            enclosing_class: Some(name),
            enclosing_class_fqn: Some(type_fqn),
            ..identity
        }
    }
}

/// Whether the name of an entity of this kind is seen in the function that
/// declares it alone: those of its objects have the kind of a method.
fn is_seen_in_its_block(kind: &EntityKind) -> bool {
    matches!(
        kind,
        EntityKind::Function
            | EntityKind::Class
            | EntityKind::Interface
            | EntityKind::Enum
            | EntityKind::PythonFunction
            | EntityKind::PythonClass
            | EntityKind::PythonConstant
            | EntityKind::KotlinFunction
            | EntityKind::KotlinMethod
            | EntityKind::CSharpLocalFunction
    )
}

/// `true` for a JS/TS or Kotlin variable declared inside a function, method
/// or lambda body: a local that nothing outside its body can reference.
/// Indexed, it took the enclosing class's FQN (`CdpPage.url`) and captured
/// `this.url()` calls meant for an inherited method (issue #41). The calls
/// of its initializer stay on the enclosing entity.
fn is_function_local_variable(
    file: &FileContext<'_>,
    kind: &EntityKind,
    node: Option<Node<'_>>,
) -> bool {
    let Some(node) = node else {
        return false;
    };
    match (file.lang_name, kind) {
        ("typescript" | "javascript", EntityKind::Constant) => {
            file.types.is_in_function(node.start_byte())
        }
        ("kotlin", EntityKind::KotlinProperty) => node.parent().is_some_and(|parent| {
            matches!(
                parent.kind(),
                "block" | "lambda_literal" | "when_entry" | "when_subject"
            )
        }),
        _ => false,
    }
}

/// Extracts decorators/annotations from the entity node; Python additionally
/// collects decorator names for display.
fn extract_entity_decorators(
    entity_node: Option<Node<'_>>,
    source_bytes: &[u8],
    lang_name: &str,
) -> Vec<String> {
    let mut decorators = if let Some(node) = entity_node {
        extract_decorators(node, source_bytes, lang_name)
    } else {
        Vec::new()
    };

    // Phase 5: For Python entities, extract decorator names for display
    if lang_name == "python"
        && let Some(entity_n) = entity_node
    {
        python::extract_decorator_names_python(entity_n, source_bytes, &mut decorators);
    }

    decorators
}

/// Mutable state threaded through the FQN qualification helpers: the base
/// FQN/enclosing class from `compute_fqn_and_context`, plus the inputs each
/// language qualification needs.
struct FqnEnrichment<'a> {
    name: &'a str,
    kind: &'a EntityKind,
    node: Option<Node<'a>>,
    source_bytes: &'a [u8],
    lang_name: &'a str,
    package_prefix: &'a Option<String>,
    fqn: String,
    enclosing_class: Option<String>,
    enclosing_class_fqn: Option<String>,
}

impl FqnEnrichment<'_> {
    /// Prefix FQN with Java package name if available
    fn apply_java_package(&mut self) {
        if self.lang_name == "java"
            && let Some(pkg) = self.package_prefix
        {
            self.fqn = format!("{}.{}", pkg, self.fqn);
        }
    }

    /// Kotlin: prefix the FQN with the package (issue #39) and record the
    /// member's package-qualified enclosing type, so implicit-`this` calls
    /// and the CONTAINS auto-link match it by FQN rather than by bare name.
    fn apply_kotlin_package(&mut self) {
        if self.lang_name != "kotlin" {
            return;
        }
        if let Some(pkg) = self.package_prefix {
            self.fqn = format!("{}.{}", pkg, self.fqn);
        }
        if self.enclosing_class.is_some() {
            self.enclosing_class_fqn = self
                .fqn
                .strip_suffix(self.name)
                .and_then(|prefix| prefix.strip_suffix('.'))
                .filter(|prefix| !prefix.is_empty())
                .map(str::to_string);
        }
    }

    /// Markdown: derive the FQN from the file path so entities of different
    /// files don't collide. A document also takes the display name
    /// `<repo>::<file>`, which is returned.
    fn apply_markdown_identity(&mut self, repo_name: &str, file_path: &str) -> Option<String> {
        if self.lang_name != "markdown" {
            return None;
        }
        match self.kind {
            EntityKind::MarkdownDocument => {
                self.fqn = file_path.to_string();
                Some(format!("{repo_name}::{file_path}"))
            }
            EntityKind::MarkdownSection => {
                let chain = self.node.map_or_else(
                    || self.name.to_string(),
                    |node| markdown::build_markdown_fqn(node, self.source_bytes),
                );
                self.fqn = format!("{file_path}::{chain}");
                None
            }
            _ => None,
        }
    }

    /// C and C++: the FQN holds the namespaces and the classes `scope` around
    /// the entity. A macro is of none.
    fn apply_cpp_scope(&mut self, scope: Option<String>) {
        if !matches!(self.lang_name, "c" | "cpp" | "objc" | "objcpp") {
            return;
        }
        if self.kind == &EntityKind::ObjcCategory {
            // Its members are those of the class.
            let class = self.name.split('(').next().unwrap_or(self.name);
            self.fqn = class.to_string();
            return;
        }
        self.fqn = match &scope {
            Some(scope) => format!("{scope}::{}", self.name),
            None => self.name.to_string(),
        };
        self.enclosing_class.clone_from(&scope);
        self.enclosing_class_fqn = scope;
    }

    /// C#: namespace-qualified FQN — the file-scoped namespace pre-pass
    /// supplies the outermost scope, then an ancestor walk collects block
    /// namespaces and containing types (plan §3.2). Namespace entities
    /// anchor at their own name and are skipped by the prefix logic.
    fn apply_csharp_scope(&mut self) {
        if !is_csharp_kind(self.kind) {
            return;
        }
        let Some(node) = self.node else {
            return;
        };
        let is_namespace_decl = self.kind == &EntityKind::CSharpNamespace
            && matches!(
                node.kind(),
                "namespace_declaration" | "file_scoped_namespace_declaration"
            );
        if is_namespace_decl {
            if let Some(anc) = csharp::build_csharp_fqn_prefix(node, self.source_bytes) {
                self.fqn = format!("{}.{}", anc, self.name);
                self.enclosing_class_fqn = Some(anc);
            }
        } else {
            let mut parts: Vec<String> = Vec::new();
            if self.lang_name == "csharp"
                && let Some(pkg) = self.package_prefix
            {
                parts.push(pkg.clone());
            }
            if let Some(anc) = csharp::build_csharp_fqn_prefix(node, self.source_bytes) {
                parts.push(anc);
            }
            if !parts.is_empty() {
                let prefix = parts.join(".");
                self.fqn = format!("{}.{}", prefix, self.name);
                self.enclosing_class_fqn = Some(prefix);
            }
            if let Some(innermost) = csharp::innermost_enclosing_type(node, self.source_bytes) {
                self.enclosing_class = Some(innermost);
            }
        }
    }
}

/// For class-like kinds, extracts extends/implements plus the
/// language-specific annotation/decorator/type references from the class AST
/// node.
fn extract_class_inheritance(
    lang_name: &str,
    class_node: Node<'_>,
    source_bytes: &[u8],
    types: &DeclaredTypes,
    reference_intents: &mut Vec<ReferenceIntent>,
) {
    if lang_name == "javascript" {
        javascript::extract_class_inheritance_js(class_node, source_bytes, reference_intents);
        // Extract decorator references for JavaScript (e.g., @Component, @Injectable)
        // Decorators may be in the parent node (export_statement) rather than class_declaration
        let decorator_node = class_node
            .parent()
            .filter(|p| p.kind() == "export_statement")
            .unwrap_or(class_node);
        extract_decorator_references(decorator_node, source_bytes, reference_intents);
    } else if lang_name == "typescript" {
        typescript::extract_class_inheritance(class_node, source_bytes, reference_intents);
        // Extract decorator references (e.g., @Component, @NgModule)
        // Decorators may be in the parent node (export_statement) rather than class_declaration
        let decorator_node = class_node
            .parent()
            .filter(|p| p.kind() == "export_statement")
            .unwrap_or(class_node);
        extract_decorator_references(decorator_node, source_bytes, reference_intents);
        // Extract type references (e.g., constructor parameters, property types)
        extract_type_references(class_node, source_bytes, reference_intents);
    } else if lang_name == "java" {
        // Extract extends/implements from Java class/interface declarations
        java::extract_class_inheritance_java(class_node, source_bytes, reference_intents);
        // Extract annotation references (e.g., @Component, @Autowired)
        java::extract_annotation_references(class_node, source_bytes, reference_intents);
        // Extract type references (e.g., constructor parameters, field types)
        extract_type_references(class_node, source_bytes, reference_intents);
    } else if lang_name == "kotlin" {
        // Extract extends/implements from Kotlin class/interface declarations
        kotlin::extract_class_inheritance_kotlin(class_node, source_bytes, reference_intents);
        // Extract type references (e.g., constructor parameters, property types, annotations)
        kotlin::extract_type_references(class_node, source_bytes, types, reference_intents);
    } else if lang_name == "csharp" {
        // Extract extends/implements from the C# base_list using the
        // §3.3 heuristic (first entry extends unless `^I[A-Z]`, …)
        csharp::extract_class_inheritance_csharp(class_node, source_bytes, reference_intents);
        // Extract attribute references (e.g., [Obsolete], [Authorize]) —
        // attributes live in attribute_list children, not modifiers.
        csharp::extract_attribute_references(class_node, source_bytes, reference_intents);
        // Extract type references (e.g., property types, generic args)
        csharp::extract_type_references_csharp(class_node, source_bytes, types, reference_intents);
    } else if matches!(lang_name, "c" | "cpp" | "objc" | "objcpp") {
        cpp::extract_class_references_cpp(class_node, source_bytes, types, reference_intents);
    }
}

/// Extract text below header/document entity for each markdown entity and
/// store it as the entity's embed text.
fn set_markdown_embed_text(
    entity: &mut ParsedEntity,
    lang_name: &str,
    entity_node: Option<Node<'_>>,
    source_bytes: &[u8],
) {
    if lang_name != "markdown" {
        return;
    }
    let Some(node) = entity_node else {
        return;
    };

    let body = match entity.kind {
        EntityKind::MarkdownDocument => markdown::extract_document_intro(node, source_bytes),
        EntityKind::MarkdownSection => node.utf8_text(source_bytes).unwrap_or("").to_string(),
        _ => String::new(),
    };
    let header = format!("[{}] {}", entity.kind, entity.name);
    let location = format!("File: {}:{}", entity.file_path, entity.start_line);
    entity.embed_text = format!("{header}\n{location}\n\n{body}");
}
