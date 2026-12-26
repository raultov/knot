use super::*;
use crate::models::{EntityKind, ReferenceIntent};
use crate::pipeline::parser::test_utils::parse_repo;

/// Collect the method names of every `Call` intent on an entity.
fn call_method_names(entity: &ParsedEntity) -> Vec<&str> {
    entity
        .reference_intents
        .iter()
        .filter_map(|r| match r {
            ReferenceIntent::Call { method, .. } => Some(method.as_str()),
            _ => None,
        })
        .collect()
}

/// Collect the method names of receiver-less `Call` intents — the bare
/// decorator/annotation calls like `@staticmethod` or `@dataclass`.
fn receiverless_call_method_names(entity: &ParsedEntity) -> Vec<&str> {
    entity
        .reference_intents
        .iter()
        .filter_map(|r| match r {
            ReferenceIntent::Call {
                method, receiver, ..
            } if receiver.is_none() => Some(method.as_str()),
            _ => None,
        })
        .collect()
}

/// Collect the referenced type names of every `TypeReference` intent.
fn type_reference_names(entity: &ParsedEntity) -> Vec<&str> {
    entity
        .reference_intents
        .iter()
        .filter_map(|r| match r {
            ReferenceIntent::TypeReference { type_name, .. } => Some(type_name.as_str()),
            _ => None,
        })
        .collect()
}

/// Collect the referenced value names of every `ValueReference` intent.
fn value_reference_names(entity: &ParsedEntity) -> Vec<&str> {
    entity
        .reference_intents
        .iter()
        .filter_map(|r| match r {
            ReferenceIntent::ValueReference { value_name, .. } => Some(value_name.as_str()),
            _ => None,
        })
        .collect()
}

/// Collect the parent names of every `Extends` intent.
fn extends_parent_names(entity: &ParsedEntity) -> Vec<&str> {
    entity
        .reference_intents
        .iter()
        .filter_map(|r| match r {
            ReferenceIntent::Extends { parent, .. } => Some(parent.as_str()),
            _ => None,
        })
        .collect()
}

/// Collect the interface names of every `Implements` intent.
fn implements_interface_names(entity: &ParsedEntity) -> Vec<&str> {
    entity
        .reference_intents
        .iter()
        .filter_map(|r| match r {
            ReferenceIntent::Implements { interface, .. } => Some(interface.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn test_extract_entities_empty_source_java() {
    let source = "";
    let result = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        "",
        "java",
        "/test.java",
        "test-repo",
    );

    // Empty source should still return Ok with empty vec
    assert!(result.is_ok());
    assert!(result.unwrap().is_empty());
}

#[test]
fn test_extract_entities_empty_source_typescript() {
    let source = "";
    let result = extract_entities(
        source,
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "",
        "typescript",
        "/test.ts",
        "test-repo",
    );

    assert!(result.is_ok());
    assert!(result.unwrap().is_empty());
}

#[test]
fn test_extract_entities_simple_java_class() {
    let source = "public class MyClass {}";
    let query = "(class_declaration name: (identifier) @class.name)";

    let result = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        query,
        "java",
        "/MyClass.java",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    assert_eq!(entities[0].name, "MyClass");
    assert_eq!(entities[0].kind, EntityKind::Class);
}

#[test]
fn test_extract_entities_simple_typescript_function() {
    let source = "function myFunction() {}";
    let query = "(function_declaration name: (identifier) @function.name)";

    let result = extract_entities(
        source,
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        query,
        "typescript",
        "/test.ts",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    assert_eq!(entities[0].name, "myFunction");
    assert_eq!(entities[0].kind, EntityKind::Function);
}

#[test]
fn test_extract_entities_with_signature() {
    let source = "public void testMethod(String param) {}";
    let query = "(method_declaration name: (identifier) @method.name (#any-of? @method.name \"testMethod\"))";

    let result = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        query,
        "java",
        "/Test.java",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
}

#[test]
fn test_extract_entities_interface_java() {
    let source = "public interface MyInterface {}";
    // Use identifier instead of type_identifier for interface names in Java
    let query = "(interface_declaration name: (identifier) @interface.name)";

    let result = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        query,
        "java",
        "/MyInterface.java",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    assert_eq!(entities[0].kind, EntityKind::Interface);
}

#[test]
fn test_extract_entities_enum_java() {
    let source = "public enum Color { RED, GREEN, BLUE }";
    let query = "(enum_declaration name: (identifier) @enum.name)";

    let result = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        query,
        "java",
        "/Color.java",
        "test-repo",
    );

    assert!(result.is_ok());
}

#[test]
fn test_extract_entities_constant_typescript() {
    let source = "const MY_CONSTANT = 42;";
    let query = "(lexical_declaration (variable_declarator name: (identifier) @constant.name))";

    let result = extract_entities(
        source,
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        query,
        "typescript",
        "/constants.ts",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    assert_eq!(entities[0].kind, EntityKind::Constant);
}

#[test]
fn test_extract_entities_with_docstring() {
    let source = "/** Test documentation */\npublic class DocClass {}";
    let query = "(class_declaration name: (identifier) @class.name)";

    let result = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        query,
        "java",
        "/DocClass.java",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    // Docstring extraction depends on comments parsing
}

#[test]
fn test_extract_entities_rust_doc_comment_reaches_docstring() {
    // Regression: Rust captures point at the identifier; the docstring
    // upward pass must re-anchor to the parent item or `///` docs never
    // reach the docstring (and therefore the embed text), leaving Rust
    // definitions unfindable by behavior.
    let source = concat!(
        "/// Authenticates a user with email and password.\n",
        "pub fn login(email: &str, password: &str) -> bool { true }\n",
        "\n",
        "/// Trims and lowercases an address string.\n",
        "pub fn normalize_email(email: &str) -> String { email.to_string() }\n"
    );
    let query = "(function_item name: (identifier) @rust.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_rust::LANGUAGE.into(),
        query,
        "rust",
        "/lib.rs",
        "test-repo",
    )
    .expect("rust extraction failed");

    let login = result
        .iter()
        .find(|e| e.name == "login")
        .expect("login entity missing");
    assert_eq!(
        login.docstring.as_deref(),
        Some("Authenticates a user with email and password."),
        "login docstring must be captured from the preceding /// comment"
    );

    let normalize = result
        .iter()
        .find(|e| e.name == "normalize_email")
        .expect("normalize_email entity missing");
    assert_eq!(
        normalize.docstring.as_deref(),
        Some("Trims and lowercases an address string."),
        "each function must get its own docstring, not its neighbour's"
    );
}

#[test]
fn test_extract_entities_rust_struct_doc_comment_reaches_docstring() {
    let source = "/// Represents a simple counter.\npub struct Counter { count: u32 }";
    let query = "(struct_item name: (type_identifier) @rust.struct.name)";

    let result = extract_entities(
        source,
        tree_sitter_rust::LANGUAGE.into(),
        query,
        "rust",
        "/lib.rs",
        "test-repo",
    )
    .expect("rust extraction failed");

    let counter = result
        .iter()
        .find(|e| e.name == "Counter")
        .expect("Counter entity missing");
    assert_eq!(
        counter.docstring.as_deref(),
        Some("Represents a simple counter."),
        "struct docstring must be captured from the preceding /// comment"
    );
}

/// BDD contract (recall bug): a Rust function's parameter list must land in
/// the signature so its type vocabulary (`LoginRequest`, `&str`, …) reaches
/// the embed text. The `rust.scm` query yields two duplicate matches per
/// function (one with `parameters: (parameters) @signature`, one fallback
/// without); if dedup keeps the match lacking the signature, every Rust
/// definition embeds as `[kind] name + file` alone.
#[test]
fn test_extract_rust_function_signature_is_extracted() {
    let source = "pub fn login(email: &str, password: &str) -> bool { true }";
    // The real production query: it alternates `function_item` into two
    // duplicate patterns (with and without `parameters: (parameters)
    // @signature`), so this test exercises the dedup tie-break.
    let query = include_str!("../../../../queries/rust.scm");

    let result = extract_entities(
        source,
        tree_sitter_rust::LANGUAGE.into(),
        query,
        "rust",
        "/lib.rs",
        "test-repo",
    )
    .expect("rust extraction failed");

    assert!(
        result.iter().any(|e| e.name == "login"),
        "login entity must be extracted exactly once"
    );
    let login = result
        .iter()
        .find(|e| e.name == "login")
        .expect("login entity missing");
    let sig = login
        .signature
        .as_deref()
        .expect("login signature must be captured from the parameters node");
    assert!(
        sig.contains("email") && sig.contains("password"),
        "signature must carry the parameter names, got: {sig}"
    );
}

#[test]
fn test_extract_entities_multiple_entities_java() {
    let source = "public class FirstClass {} public class SecondClass {}";
    let query = "(class_declaration name: (identifier) @class.name)";

    let result = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        query,
        "java",
        "/Classes.java",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert_eq!(entities.len(), 2);
    assert_eq!(entities[0].name, "FirstClass");
    assert_eq!(entities[1].name, "SecondClass");
}

#[test]
fn test_extract_entities_nested_class() {
    let source = "public class Outer { public class Inner {} }";
    let query = "(class_declaration name: (identifier) @class.name)";

    let result = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        query,
        "java",
        "/Outer.java",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    // Should find both outer and inner classes
    assert!(!entities.is_empty());
}

#[test]
fn test_extract_entities_file_path_preservation() {
    let file_path = "/src/main/java/com/example/MyClass.java";
    let source = "public class MyClass {}";
    let query = "(class_declaration name: (identifier) @class.name)";

    let result = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        query,
        "java",
        file_path,
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    assert_eq!(entities[0].file_path, file_path);
}

#[test]
fn test_extract_entities_repo_name_preservation() {
    let repo_name = "my-awesome-repo";
    let source = "public class MyClass {}";
    let query = "(class_declaration name: (identifier) @class.name)";

    let result = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        query,
        "java",
        "/MyClass.java",
        repo_name,
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    assert_eq!(entities[0].repo_name, repo_name);
}

#[test]
fn test_extract_entities_start_line_calculation() {
    let source = "\n\n\npublic class MyClass {}";
    let query = "(class_declaration name: (identifier) @class.name)";

    let result = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        query,
        "java",
        "/MyClass.java",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    // Line should be 4 (1-indexed, after 3 newlines)
    assert_eq!(entities[0].start_line, 4);
}

#[test]
fn test_extract_entities_language_name_preserved() {
    let source = "public class MyClass {}";
    let query = "(class_declaration name: (identifier) @class.name)";

    let result_java = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        query,
        "java",
        "/MyClass.java",
        "test-repo",
    );

    assert!(result_java.is_ok());
    let entities_java = result_java.unwrap();
    assert!(!entities_java.is_empty());
    // Language is part of the model but not directly accessible via public getter
    // This is tested indirectly through extraction behavior
}

#[test]
fn test_extract_entities_deduplication_javascript() {
    // Test deduplication with overlapping patterns in JavaScript
    // The actual javascript.scm has patterns that can capture the same node
    // multiple times due to tree-sitter query semantics
    let source = r#"
        function myFunc() {}
        var myVar = 42;
    "#;

    // Use a simple query that extracts both functions and constants
    let query = r#"
        (function_declaration name: (identifier) @function.name)
        (variable_declaration
          (variable_declarator
            name: (identifier) @constant.name))
    "#;

    let result = extract_entities(
        source,
        tree_sitter_javascript::LANGUAGE.into(),
        query,
        "javascript",
        "/test.js",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();

    // Should have 2 unique entities
    assert_eq!(
        entities.len(),
        2,
        "Should have exactly 2 unique entities: function and constant"
    );

    // Verify myFunc is captured as function
    let func_entity = entities.iter().find(|e| e.name == "myFunc");
    assert!(func_entity.is_some());
    assert_eq!(func_entity.unwrap().kind, EntityKind::Function);

    // Verify myVar is captured as constant
    let const_entity = entities.iter().find(|e| e.name == "myVar");
    assert!(const_entity.is_some());
    assert_eq!(const_entity.unwrap().kind, EntityKind::Constant);
}

#[test]
fn test_extract_entities_deduplication_respects_file_path() {
    // Same entity name in different "files" should NOT be deduplicated
    let source = "var myVar = 42;";
    let query = "(variable_declaration (variable_declarator name: (identifier) @constant.name))";

    // Extract from "file1"
    let result1 = extract_entities(
        source,
        tree_sitter_javascript::LANGUAGE.into(),
        query,
        "javascript",
        "/file1.js",
        "test-repo",
    );

    // Extract from "file2"
    let result2 = extract_entities(
        source,
        tree_sitter_javascript::LANGUAGE.into(),
        query,
        "javascript",
        "/file2.js",
        "test-repo",
    );

    assert!(result1.is_ok());
    assert!(result2.is_ok());

    let entities1 = result1.unwrap();
    let entities2 = result2.unwrap();

    // Each file should have 1 entity
    assert_eq!(entities1.len(), 1);
    assert_eq!(entities2.len(), 1);

    // Same name but different file paths
    assert_eq!(entities1[0].name, "myVar");
    assert_eq!(entities2[0].name, "myVar");
    assert_ne!(entities1[0].file_path, entities2[0].file_path);
}

#[test]
fn test_extract_entities_deduplication_respects_kind() {
    // Hypothetical scenario: same name used for class and function
    // (unrealistic in real code, but tests the deduplication logic)
    let source = r#"
        class MyEntity {}
        function MyEntity() {}
    "#;

    let query = r#"
        (class_declaration name: (identifier) @class.name)
        (function_declaration name: (identifier) @function.name)
    "#;

    let result = extract_entities(
        source,
        tree_sitter_javascript::LANGUAGE.into(),
        query,
        "javascript",
        "/test.js",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();

    // Should have 2 entities with same name but different kinds
    assert_eq!(
        entities.len(),
        2,
        "Should keep both entities with same name but different kinds"
    );

    let class_entity = entities.iter().find(|e| e.kind == EntityKind::Class);
    let function_entity = entities.iter().find(|e| e.kind == EntityKind::Function);

    assert!(class_entity.is_some());
    assert!(function_entity.is_some());
    assert_eq!(class_entity.unwrap().name, "MyEntity");
    assert_eq!(function_entity.unwrap().name, "MyEntity");
}

#[test]
fn test_extract_entities_deduplication_respects_line_number() {
    // Multiple functions with same name on different lines (overloading scenario)
    let source = r#"
        function process(x) { return x; }
        function process(x, y) { return x + y; }
    "#;

    let query = "(function_declaration name: (identifier) @function.name)";

    let result = extract_entities(
        source,
        tree_sitter_javascript::LANGUAGE.into(),
        query,
        "javascript",
        "/test.js",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();

    // Should have 2 entities (same name, same kind, different lines)
    assert_eq!(
        entities.len(),
        2,
        "Should keep both functions with same name on different lines"
    );

    // Both should be named "process"
    assert!(entities.iter().all(|e| e.name == "process"));

    // They should have different start lines
    assert_ne!(entities[0].start_line, entities[1].start_line);
}

#[test]
fn test_extract_entities_angular_decorator_references() {
    // Test the complete Angular use case that motivated this bugfix
    let source = r#"
        import { Component } from '@angular/core';
        import { AnalyticsService } from './analytics.service';
        import { SeoService } from './seo.service';

        @Component({
            selector: 'ngx-app',
            template: '<router-outlet></router-outlet>',
        })
        export class AppComponent {
            constructor(
                private analytics: AnalyticsService,
                private seo: SeoService
            ) {}
        }
    "#;

    let query = r#"
        (class_declaration name: (type_identifier) @class.name)
    "#;

    let result = extract_entities(
        source,
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        query,
        "typescript",
        "/test/app.component.ts",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();

    // Should have 1 class entity + 1 module entity
    assert_eq!(entities.len(), 2);
    let app_component = entities.iter().find(|e| e.name == "AppComponent").unwrap();
    assert_eq!(app_component.name, "AppComponent");

    // Should have captured decorator references
    let decorator_refs: Vec<_> = app_component
        .reference_intents
        .iter()
        .filter(|r| matches!(r, ReferenceIntent::ValueReference { value_name, .. } if value_name == "Component"))
        .collect();
    assert!(
        !decorator_refs.is_empty(),
        "Should capture @Component decorator reference"
    );

    // Should have captured type references from constructor parameters
    let analytics_refs: Vec<_> = app_component
        .reference_intents
        .iter()
        .filter(|r| matches!(r, ReferenceIntent::TypeReference { type_name, .. } if type_name == "AnalyticsService"))
        .collect();
    assert!(
        !analytics_refs.is_empty(),
        "Should capture AnalyticsService type reference from constructor"
    );

    let seo_refs: Vec<_> = app_component
        .reference_intents
        .iter()
        .filter(|r| matches!(r, ReferenceIntent::TypeReference { type_name, .. } if type_name == "SeoService"))
        .collect();
    assert!(
        !seo_refs.is_empty(),
        "Should capture SeoService type reference from constructor"
    );
}

#[test]
fn test_extract_entities_angular_ngmodule_references() {
    // Test NgModule decorator with component references
    let source = r#"
        import { NgModule } from '@angular/core';
        import { AppComponent } from './app.component';
        import { UserComponent } from './user.component';

        @NgModule({
            declarations: [AppComponent, UserComponent],
            bootstrap: [AppComponent]
        })
        export class AppModule {}
    "#;

    let query = r#"
        (class_declaration name: (type_identifier) @class.name)
    "#;

    let result = extract_entities(
        source,
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        query,
        "typescript",
        "/test/app.module.ts",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();

    // Should have 1 class entity + 1 module entity
    assert_eq!(entities.len(), 2);
    let app_module = entities.iter().find(|e| e.name == "AppModule").unwrap();
    assert_eq!(app_module.name, "AppModule");

    // Should capture NgModule decorator reference
    let ngmodule_refs: Vec<_> = app_module
        .reference_intents
        .iter()
        .filter(|r| matches!(r, ReferenceIntent::ValueReference { value_name, .. } if value_name == "NgModule"))
        .collect();
    assert!(
        !ngmodule_refs.is_empty(),
        "Should capture @NgModule decorator reference"
    );

    // Should capture AppComponent references from decorator arguments
    let app_component_refs: Vec<_> = app_module
        .reference_intents
        .iter()
        .filter(|r| matches!(r, ReferenceIntent::ValueReference { value_name, .. } if value_name == "AppComponent"))
        .collect();
    assert!(
        app_component_refs.len() >= 2,
        "Should capture AppComponent references (appears in declarations and bootstrap)"
    );

    // Should capture UserComponent reference from decorator arguments
    let user_component_refs: Vec<_> = app_module
        .reference_intents
        .iter()
        .filter(|r| matches!(r, ReferenceIntent::ValueReference { value_name, .. } if value_name == "UserComponent"))
        .collect();
    assert!(
        !user_component_refs.is_empty(),
        "Should capture UserComponent reference from declarations"
    );
}

// ============================================================
// Phase 3: CSS Support Tests
// ============================================================

#[test]
fn test_extract_entities_css_class() {
    let source = ".btn-primary { color: blue; }";
    let query = "(class_selector (class_name) @css.class)";

    let result = extract_entities(
        source,
        tree_sitter_css::LANGUAGE.into(),
        query,
        "css",
        "/styles.css",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    assert_eq!(entities[0].name, "btn-primary");
    assert_eq!(entities[0].kind, EntityKind::CssClass);
}

#[test]
fn test_extract_entities_css_id() {
    let source = "#header { background: white; }";
    let query = "(id_selector (id_name) @css.id)";

    let result = extract_entities(
        source,
        tree_sitter_css::LANGUAGE.into(),
        query,
        "css",
        "/styles.css",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    assert_eq!(entities[0].name, "header");
    assert_eq!(entities[0].kind, EntityKind::CssId);
}

#[test]
fn test_extract_entities_css_multiple_classes() {
    let source = ".btn-primary { color: blue; } .btn-secondary { color: gray; }";
    let query = "(class_selector (class_name) @css.class)";

    let result = extract_entities(
        source,
        tree_sitter_css::LANGUAGE.into(),
        query,
        "css",
        "/styles.css",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert_eq!(entities.len(), 2);
    assert_eq!(entities[0].name, "btn-primary");
    assert_eq!(entities[1].name, "btn-secondary");
}

// ============================================================
// Phase 3: SCSS Support Tests
// ============================================================

#[test]
fn test_extract_scss_and_css_classes_together() {
    // Test that SCSS mixin and CSS class extraction work
    let css_source = ".btn { padding: 10px; } .btn-primary { color: blue; }";
    let query = "(class_selector (class_name) @css.class)";

    let result = extract_entities(
        css_source,
        tree_sitter_css::LANGUAGE.into(),
        query,
        "css",
        "/styles.css",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();

    // Should extract both CSS classes
    assert!(
        entities
            .iter()
            .any(|e| e.name == "btn" && e.kind == EntityKind::CssClass)
    );
    assert!(
        entities
            .iter()
            .any(|e| e.name == "btn-primary" && e.kind == EntityKind::CssClass)
    );
}

#[test]
fn test_extract_entities_scss_mixin() {
    let source = "@mixin flex-center { display: flex; justify-content: center; }";
    let query = "(mixin_statement name: (identifier) @scss.mixin)";

    let result = extract_entities(
        source,
        tree_sitter_scss::language(),
        query,
        "scss",
        "/styles.scss",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    assert_eq!(entities[0].name, "flex-center");
    assert_eq!(entities[0].kind, EntityKind::ScssMixin);
}

#[test]
fn test_extract_entities_scss_function() {
    let source = "@function calculate-rem($value) { @return $value / 16 * 1rem; }";
    let query = "(function_statement name: (identifier) @scss.function)";

    let result = extract_entities(
        source,
        tree_sitter_scss::language(),
        query,
        "scss",
        "/styles.scss",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    assert_eq!(entities[0].name, "calculate-rem");
    assert_eq!(entities[0].kind, EntityKind::ScssFunction);
}

// ============================================================
// Phase 4: Hybrid Web Ecosystem Tests
// ============================================================

#[test]
fn test_extract_dom_references_and_css_class_usage() {
    let source = "function initApp() { const app = document.getElementById('app-container'); element.classList.add('active'); }";
    let query = include_str!("../../../../queries/javascript.scm");

    let result = extract_entities(
        source,
        tree_sitter_javascript::LANGUAGE.into(),
        query,
        "javascript",
        "/app.js",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();

    assert!(!entities.is_empty(), "Should extract function definition");

    // Regression: DOM/CSS call sites must attach to *some* indexed entity
    // (the containment winner — in this single-line fixture both the `app`
    // constant and `initApp` span line 1). Before the
    // `collect_dom_css_references` post pass the intents were dropped
    // entirely by the per-match mechanism.
    assert!(
        entities.iter().any(|e| e
            .reference_intents
            .iter()
            .any(|i| matches!(i, ReferenceIntent::DomElementReference { element_id, .. } if element_id == "app-container"))),
        "DomElementReference for app-container must reach an entity, got {:?}",
        entities
            .iter()
            .flat_map(|e| e.reference_intents.iter())
            .collect::<Vec<_>>()
    );
    assert!(
        entities.iter().any(|e| e
            .reference_intents
            .iter()
            .any(|i| matches!(i, ReferenceIntent::CssClassUsage { class_name, .. } if class_name == "active"))),
        "CssClassUsage for active must reach an entity"
    );
}

#[test]
fn test_extract_css_class_usage_in_function() {
    let source = "function toggleClass() { element.classList.add('btn-primary'); element.className = 'active'; }";
    let query = include_str!("../../../../queries/javascript.scm");

    let result = extract_entities(
        source,
        tree_sitter_javascript::LANGUAGE.into(),
        query,
        "javascript",
        "/app.js",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();

    // Should extract the function definition
    assert!(!entities.is_empty(), "Should extract toggleClass function");

    let toggle = entities
        .iter()
        .find(|e| e.name == "toggleClass")
        .expect("toggleClass extracted");
    assert!(
        toggle
            .reference_intents
            .iter()
            .any(|i| matches!(i, ReferenceIntent::CssClassUsage { class_name, .. } if class_name == "btn-primary")),
        "classList.add('btn-primary') must surface: {:?}",
        toggle.reference_intents
    );
    assert!(
        toggle
            .reference_intents
            .iter()
            .any(|i| matches!(i, ReferenceIntent::CssClassUsage { class_name, .. } if class_name == "active")),
        "className assignment must surface: {:?}",
        toggle.reference_intents
    );
}

#[test]
fn test_extract_html_elements_and_attributes() {
    let source = r#"<div id="main" class="container"> <button class="btn btn-primary">Click</button> </div>"#;
    let query = include_str!("../../../../queries/html.scm");

    let result = extract_entities(
        source,
        tree_sitter_html::LANGUAGE.into(),
        query,
        "html",
        "/index.html",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();

    // Should extract HTML ids and classes
    let has_id = entities
        .iter()
        .any(|e| e.name == "main" && e.kind == EntityKind::HtmlId);
    let has_class = entities
        .iter()
        .any(|e| e.name == "container" && e.kind == EntityKind::HtmlClass);

    assert!(has_id, "Should extract HTML id 'main'");
    assert!(has_class, "Should extract HTML class 'container'");
}

#[test]
fn test_extract_html_with_custom_elements() {
    let source = r#"<html>
<head>
<app-header></app-header>
<custom-widget></custom-widget>
</head>
</html>"#;
    let query = include_str!("../../../../queries/html.scm");

    let result = extract_entities(
        source,
        tree_sitter_html::LANGUAGE.into(),
        query,
        "html",
        "/index.html",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();

    // Should extract custom HTML elements (Web Components)
    let has_custom_element = entities.iter().any(|e| {
        e.kind == EntityKind::HtmlElement && (e.name == "app-header" || e.name == "custom-widget")
    });

    assert!(has_custom_element, "Should extract custom HTML elements");
}

#[test]
fn test_extract_javascript_with_class_and_function() {
    let source = r#"
    class DataService {
        fetchData() { return fetch('/api/data'); }
    }

    function initApp() {
        const service = new DataService();
        service.fetchData();
    }
    "#;
    let query = include_str!("../../../../queries/javascript.scm");

    let result = extract_entities(
        source,
        tree_sitter_javascript::LANGUAGE.into(),
        query,
        "javascript",
        "/app.js",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();

    // Should extract class, method, and function
    assert!(
        entities
            .iter()
            .any(|e| e.name == "DataService" && e.kind == EntityKind::Class)
    );
    assert!(
        entities
            .iter()
            .any(|e| e.name == "fetchData" && e.kind == EntityKind::Method)
    );
    assert!(
        entities
            .iter()
            .any(|e| e.name == "initApp" && e.kind == EntityKind::Function)
    );
}

#[test]
fn test_extract_hybrid_ecosystem_full_integration() {
    // This test simulates a mini SPA with HTML, JS, and CSS
    let html_source = r#"<!DOCTYPE html>
<html>
<head>
<link rel="stylesheet" href="app.css">
</head>
<body>
<div id="app-root" class="container">Content</div>
<script src="app.js"></script>
</body>
</html>"#;

    // Use the HTML-specific extraction function that includes file imports
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_html::LANGUAGE.into())
        .expect("Failed to set HTML language");
    let tree = parser
        .parse(html_source, None)
        .expect("Failed to parse HTML");

    let entities = crate::pipeline::parser::languages::html::extract_entities_html(
        tree.root_node(),
        html_source.as_bytes(),
        "/index.html",
        "test-repo",
    );

    assert!(!entities.is_empty(), "Should extract some entities");

    // Should have CSS import
    let has_css_import = entities.iter().any(|e| {
        e.reference_intents.iter().any(|ri| {
            matches!(ri, ReferenceIntent::CssFileImport { file_path, .. } if file_path == "app.css")
        })
    });
    assert!(has_css_import, "Should capture CSS import");

    // Should have JS import
    let has_js_import = entities.iter().any(|e| {
        e.reference_intents.iter().any(|ri| {
            matches!(ri, ReferenceIntent::HtmlFileImport { file_path, .. } if file_path == "app.js")
        })
    });
    assert!(has_js_import, "Should capture JS import");

    // Should have HTML ID
    let has_html_id = entities
        .iter()
        .any(|e| e.name == "app-root" && e.kind == EntityKind::HtmlId);
    assert!(has_html_id, "Should capture HTML id 'app-root'");

    // Should have HTML class
    let has_html_class = entities
        .iter()
        .any(|e| e.name == "container" && e.kind == EntityKind::HtmlClass);
    assert!(has_html_class, "Should capture HTML class 'container'");
}

// ============================================================
// Python extraction tests (Phase 2)
// ============================================================

#[test]
fn test_extract_python_class() {
    let source = "class User:\n    pass";
    let query = "(class_definition name: (identifier) @python.class.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/User.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    assert_eq!(entities[0].kind, EntityKind::PythonClass);
    assert_eq!(entities[0].name, "User");
}

#[test]
fn test_extract_python_function() {
    let source = "def process_data():\n    pass";
    let query = "(function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/utils.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    assert_eq!(entities[0].kind, EntityKind::PythonFunction);
    assert_eq!(entities[0].name, "process_data");
}

#[test]
fn test_extract_python_multiple_classes() {
    let source = "class Foo:\n    pass\nclass Bar:\n    pass";
    let query = "(class_definition name: (identifier) @python.class.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/multi.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert_eq!(entities.len(), 2);
    let names: Vec<_> = entities.iter().map(|e| e.name.clone()).collect();
    assert!(names.contains(&"Foo".to_string()));
    assert!(names.contains(&"Bar".to_string()));
}

#[test]
fn test_extract_python_async_function() {
    let source = "async def fetch_data():\n    pass";
    let query = include_str!("../../../../queries/python.scm");

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/async_example.py",
        "test-repo",
    );

    assert!(result.is_ok(), "Failed to extract: {:?}", result.err());
    let entities = result.unwrap();
    assert!(
        !entities.is_empty(),
        "No entities extracted from async function"
    );
    let async_entity = entities
        .iter()
        .find(|e| e.name == "fetch_data")
        .expect("Should have fetch_data function");
    assert_eq!(async_entity.kind, EntityKind::PythonFunction);
}

#[test]
fn test_extract_python_with_signature() {
    let source = "def greet(name: str) -> str:\n    return f\"Hello {name}\"";
    let query = "(function_definition name: (identifier) @python.function.name parameters: (parameters) @python.signature)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/with_sig.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    assert_eq!(entities[0].name, "greet");
    assert!(entities[0].signature.is_some());
}

// ============================================================
// Python call extraction tests (Phase 3)
// ============================================================

#[test]
fn test_extract_python_direct_function_call() {
    let source = "def caller():\n    fetch_data()";
    let query = "(function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/calls.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    let caller = entities.iter().find(|e| e.name == "caller").unwrap();
    assert!(!caller.reference_intents.is_empty());
    let call = &caller.reference_intents[0];
    match call {
        ReferenceIntent::Call {
            method,
            receiver,
            line,
            arg_count: _,
        } => {
            assert_eq!(method, "fetch_data");
            assert!(receiver.is_none());
            assert_eq!(*line, 2);
        }
        _ => panic!("Expected Call intent, got {:?}", call),
    }
}

#[test]
fn test_extract_python_method_call() {
    let source = "def caller():\n    user.get_email()";
    let query = "(function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/method_calls.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    let caller = entities.iter().find(|e| e.name == "caller").unwrap();
    assert!(!caller.reference_intents.is_empty());
    let call = &caller.reference_intents[0];
    match call {
        ReferenceIntent::Call {
            method,
            receiver,
            line,
            arg_count: _,
        } => {
            assert_eq!(method, "get_email");
            assert_eq!(receiver.as_deref(), Some("<user>"));
            assert_eq!(*line, 2);
        }
        _ => panic!("Expected Call intent, got {:?}", call),
    }
}

#[test]
fn test_extract_python_builtin_call() {
    let source = "def caller():\n    length = len(items)";
    let query = "(function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/builtin_calls.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    let caller = entities.iter().find(|e| e.name == "caller").unwrap();
    let call = caller
        .reference_intents
        .iter()
        .find(|c| matches!(c, ReferenceIntent::Call { method, .. } if method == "len"));
    assert!(call.is_some(), "Should have len() call intent");
}

#[test]
fn test_extract_python_method_within_class() {
    let source = "class User:\n    def greet(self):\n        print(self.name)";
    let query = "(function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/class_method.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let method = entities.iter().find(|e| e.name == "greet").unwrap();
    assert_eq!(method.kind, EntityKind::PythonMethod);
    let print_call = method
        .reference_intents
        .iter()
        .find(|c| matches!(c, ReferenceIntent::Call { method, .. } if method == "print"));
    assert!(print_call.is_some(), "Should have print() call in method");
}

#[test]
fn test_extract_python_multiple_calls_in_function() {
    let source = "def main():\n    users = fetch_users()\n    for u in users:\n        print(u)";
    let query = "(function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/multi_calls.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let main_func = entities.iter().find(|e| e.name == "main").unwrap();
    assert!(main_func.reference_intents.len() >= 2);
    let methods = call_method_names(main_func);
    assert!(methods.contains(&"fetch_users"));
    assert!(methods.contains(&"print"));
}

// ============================================================
// Python constants and imports tests (Phase 4)
// ============================================================

#[test]
fn test_extract_python_constant() {
    let source = "MAX_RETRIES = 5\nLOCAL_VAR = 10\nlowercase = 20";
    let query = include_str!("../../../../queries/python.scm");

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/constants.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let names: Vec<_> = entities.iter().map(|e| e.name.clone()).collect();
    assert!(names.contains(&"MAX_RETRIES".to_string()));
    assert!(names.contains(&"LOCAL_VAR".to_string()));
    assert!(!names.contains(&"lowercase".to_string()));
    let constant = entities.iter().find(|e| e.name == "MAX_RETRIES").unwrap();
    assert_eq!(constant.kind, EntityKind::PythonConstant);
}

#[test]
fn test_extract_python_import_statement() {
    let source = "import os, sys\ndef main():\n    pass";
    let query = "(function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/imports.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let main_func = entities.iter().find(|e| e.name == "<module>").unwrap();
    let type_refs = type_reference_names(main_func);
    assert!(type_refs.contains(&"os"), "Should have os import reference");
    assert!(
        type_refs.contains(&"sys"),
        "Should have sys import reference"
    );
}

#[test]
fn test_extract_python_import_from_statement() {
    let source = "from django.db import models, views\ndef get_data():\n    pass";
    let query = "(function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/import_from.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let func = entities.iter().find(|e| e.name == "<module>").unwrap();
    let type_refs = type_reference_names(func);
    assert!(
        type_refs.contains(&"models"),
        "Should have models import reference"
    );
    assert!(
        type_refs.contains(&"views"),
        "Should have views import reference"
    );
}

#[test]
fn test_extract_python_import_with_alias() {
    let source = "from django.db import models as db_models\ndef query():\n    pass";
    let query = "(function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/alias_import.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let func = entities.iter().find(|e| e.name == "<module>").unwrap();
    let type_refs = type_reference_names(func);
    assert!(
        type_refs.contains(&"models"),
        "Should have the name imported, not its alias"
    );
}

#[test]
fn test_extract_python_module_synthetic_entity() {
    let source = "import os\nimport sys";
    let query = ""; // No entities to extract

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/module_only.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    let module_entity = entities.iter().find(|e| e.name == "<module>").unwrap();
    assert_eq!(module_entity.kind, EntityKind::PythonModule);
    let type_refs = type_reference_names(module_entity);
    assert!(type_refs.contains(&"os"), "Should have os import in module");
    assert!(
        type_refs.contains(&"sys"),
        "Should have sys import in module"
    );
}

// ============================================================
// Python ValueReference tests (Phase 4.5)
// ============================================================

#[test]
fn test_extract_python_value_reference_keyword_arg() {
    let source = "parser.add_argument('--flag', action=EnumAction)\n";
    let query = "";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/test.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    let module = entities.iter().find(|e| e.name == "<module>").unwrap();

    let value_refs = value_reference_names(module);

    assert!(
        value_refs.contains(&"EnumAction"),
        "Should find EnumAction as ValueReference"
    );
}

#[test]
fn test_extract_python_multiple_value_references() {
    let source = "result = func(handler=MyHandler, callback=my_callback)\n";
    let query = "";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/test.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let module = entities.iter().find(|e| e.name == "<module>").unwrap();

    let value_refs = value_reference_names(module);

    assert!(value_refs.contains(&"MyHandler"));
    assert!(value_refs.contains(&"my_callback"));
    assert_eq!(value_refs.len(), 2);
}

#[test]
fn test_extract_python_value_reference_filters_keywords() {
    let source = "result = func(active=True, empty=None, context=self)\n";
    let query = "";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/test.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let module = entities.iter().find(|e| e.name == "<module>").unwrap();

    let value_refs = value_reference_names(module);

    assert!(!value_refs.contains(&"True"));
    assert!(!value_refs.contains(&"None"));
    assert!(!value_refs.contains(&"self"));
    assert_eq!(value_refs.len(), 0);
}

#[test]
fn test_extract_python_value_reference_with_calls() {
    let source = r#"
def main():
    parser = ArgumentParser()
    parser.add_argument("--action", action=MyAction)
"#;
    let query = "(function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/test.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let main = entities.iter().find(|e| e.name == "main").unwrap();

    let calls = call_method_names(main);

    assert!(calls.contains(&"ArgumentParser"));
    assert!(calls.contains(&"add_argument"));

    let value_refs = value_reference_names(main);

    assert!(value_refs.contains(&"MyAction"));
}

// ============================================================
// Phase 5: Python inheritance (EXTENDS) tests
// ============================================================

#[test]
fn test_extract_python_single_inheritance() {
    let source = "class Admin(User):\n    pass";
    let query = "(class_definition name: (identifier) @python.class.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/Admin.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert_eq!(entities[0].name, "Admin");

    let extends = extends_parent_names(&entities[0]);

    assert!(extends.contains(&"User"), "Should extend User");
}

#[test]
fn test_extract_python_multiple_inheritance() {
    let source = "class C(A, B):\n    pass";
    let query = "(class_definition name: (identifier) @python.class.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/C.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let extends = extends_parent_names(&entities[0]);

    assert!(extends.contains(&"A"));
    assert!(extends.contains(&"B"));
    assert_eq!(extends.len(), 2);
}

#[test]
fn test_extract_python_no_inheritance() {
    let source = "class Simple:\n    pass";
    let query = "(class_definition name: (identifier) @python.class.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/Simple.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let extends = extends_parent_names(&entities[0]);

    assert!(
        extends.is_empty(),
        "Class without inheritance should not have EXTENDS"
    );
}

// ============================================================
// Phase 5: Python decorator (CALLS) tests
// ============================================================

#[test]
fn test_extract_python_decorator_staticmethod() {
    let source = "class MyClass:\n    @staticmethod\n    def my_method():\n        pass";
    let query = "(class_definition name: (identifier) @python.class.name) (function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/MyClass.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let method = entities.iter().find(|e| e.name == "my_method").unwrap();

    let decorator_calls = receiverless_call_method_names(method);

    assert!(
        decorator_calls.contains(&"staticmethod"),
        "Should have staticmethod decorator call, got: {:?}",
        decorator_calls
    );
}

#[test]
fn test_extract_python_decorator_property() {
    let source = "class C:\n    @property\n    def value(self):\n        return 42";
    let query = "(class_definition name: (identifier) @python.class.name) (function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/C.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let method = entities.iter().find(|e| e.name == "value").unwrap();

    let decorator_calls = receiverless_call_method_names(method);

    assert!(decorator_calls.contains(&"property"));
}

#[test]
fn test_extract_python_decorator_class() {
    let source =
        "from dataclasses import dataclass\n\n@dataclass\nclass Point:\n    x: int\n    y: int";
    let query = "(class_definition name: (identifier) @python.class.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/Point.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let class_entity = entities.iter().find(|e| e.name == "Point").unwrap();

    let decorator_calls = receiverless_call_method_names(class_entity);

    assert!(
        decorator_calls.contains(&"dataclass"),
        "Should have @dataclass decorator call, got: {:?}",
        decorator_calls
    );
}

#[test]
fn test_extract_python_decorator_with_arguments() {
    let source = r#"
from flask import Flask
app = Flask(__name__)

@app.route("/")
def index():
return "hello"
"#;
    let query = "(class_definition name: (identifier) @python.class.name) (function_definition name: (identifier) @python.function.name) (assignment left: (identifier) @python.constant.name right: (_) (#match? @python.constant.name \"^[A-Z][A-Z0-9_]*$\"))";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/app.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let func = entities.iter().find(|e| e.name == "index").unwrap();

    let decorator_calls = call_method_names(func);

    assert!(
        decorator_calls.contains(&"route"),
        "Should have @app.route decorator, got: {:?}",
        decorator_calls
    );
}

#[test]
fn test_extract_python_decorator_multiple() {
    let source = r#"
class Service:
@staticmethod
@route("/api")
def handle():
    pass
"#;
    let query = "(class_definition name: (identifier) @python.class.name) (function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/Service.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let method = entities.iter().find(|e| e.name == "handle").unwrap();

    let decorator_calls = receiverless_call_method_names(method);

    assert!(decorator_calls.contains(&"staticmethod"));
    assert!(decorator_calls.contains(&"route"));
}

#[test]
fn test_extract_python_class_inheritance_with_decorator() {
    let source = r#"
from dataclasses import dataclass

@dataclass
class Employee(Person):
id: int
"#;
    let query = "(class_definition name: (identifier) @python.class.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/Employee.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let class_entity = entities.iter().find(|e| e.name == "Employee").unwrap();

    let extends = extends_parent_names(class_entity);

    assert!(extends.contains(&"Person"), "Should extend Person");

    let decorator_calls = receiverless_call_method_names(class_entity);

    assert!(
        decorator_calls.contains(&"dataclass"),
        "Should have @dataclass decorator"
    );
}

// ============================================================
// Phase 6: Type hints, *args/**kwargs, and Py2 syntax tests
// ============================================================

#[test]
fn test_extract_python_type_hints_in_signature() {
    let source =
        "def process(items: List[str], config: Dict[str, int]) -> Dict[str, int]:\n    return {}";
    let query = "(function_definition name: (identifier) @python.function.name parameters: (parameters) @python.signature)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/typed.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert_eq!(entities[0].name, "process");
    assert!(entities[0].signature.is_some());
    let sig = entities[0].signature.as_ref().unwrap();
    assert!(
        sig.contains("List[str]"),
        "Signature should contain List[str]"
    );
    assert!(
        sig.contains("Dict[str, int]"),
        "Signature should contain Dict[str, int]"
    );
}

#[test]
fn test_extract_python_var_args_kwargs() {
    let source = "def log(msg: str, *args, level: str = \"INFO\", **kwargs):\n    pass";
    let query = "(function_definition name: (identifier) @python.function.name parameters: (parameters) @python.signature)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/log.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert_eq!(entities[0].name, "log");
    assert!(entities[0].signature.is_some());
    let sig = entities[0].signature.as_ref().unwrap();
    assert!(
        sig.contains("*args"),
        "Signature should contain *args, got: {}",
        sig
    );
    assert!(
        sig.contains("**kwargs"),
        "Signature should contain **kwargs, got: {}",
        sig
    );
}

#[test]
fn test_extract_python_optional_return_type() {
    let source = "def find_user(user_id: int) -> Optional[Dict[str, str]]:\n    return None";
    let query = "(function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/find.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert_eq!(entities[0].name, "find_user");
    assert_eq!(entities[0].kind, EntityKind::PythonFunction);
}

#[test]
fn test_extract_python_py2_exception_syntax() {
    // Python 2 style exception: except ValueError, e:
    // tree-sitter-python handles this via the except_clause node
    let source = r#"
def handler():
try:
    raise ValueError("boom")
except ValueError, e:
    pass
"#;
    let query = "(function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/py2.py",
        "test-repo",
    );

    // Should not panic or error — the function should still be extracted
    assert!(result.is_ok());
    let entities = result.unwrap();
    let handler = entities.iter().find(|e| e.name == "handler").unwrap();
    assert_eq!(handler.kind, EntityKind::PythonFunction);
}

#[test]
fn test_extract_python_py3_exception_syntax() {
    // Python 3 style exception: except ValueError as e:
    let source = r#"
def handler():
try:
    raise ValueError("boom")
except ValueError as e:
    pass
"#;
    let query = "(function_definition name: (identifier) @python.function.name)";

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/py3.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let handler = entities.iter().find(|e| e.name == "handler").unwrap();
    assert_eq!(handler.kind, EntityKind::PythonFunction);
}

#[test]
fn test_extract_python_method_enclosing_class_is_set() {
    // Verify that Python methods get their enclosing_class from class_definition contexts
    let source = r#"
class MyService:
    def handle(self):
        pass
"#;
    let query = include_str!("../../../../queries/python.scm");

    let result = extract_entities(
        source,
        tree_sitter_python::LANGUAGE.into(),
        query,
        "python",
        "/service.py",
        "test-repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    let method = entities.iter().find(|e| e.name == "handle").unwrap();
    assert_eq!(method.kind, EntityKind::PythonMethod);
    assert_eq!(
        method.enclosing_class.as_deref(),
        Some("MyService"),
        "PythonMethod should have enclosing_class set"
    );
    assert_eq!(
        method.fqn, "MyService.handle",
        "PythonMethod FQN should be ClassName.methodName"
    );
}

// ============================================================
// Java inheritance and package FQN tests
// ============================================================

#[test]
fn test_extract_entities_java_implements() {
    let source = "class Repo implements Repository<User> {\n  void save(User u) {}\n}";
    let entities = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        include_str!("../../../../queries/java.scm"),
        "java",
        "/test.java",
        "test-repo",
    )
    .unwrap();
    let repo = entities.iter().find(|e| e.name == "Repo").unwrap();
    assert!(repo.reference_intents.iter().any(|r| matches!(
        r,
        ReferenceIntent::Implements { interface, .. } if interface == "Repository"
    )));
}

#[test]
fn test_extract_entities_java_extends() {
    let source = "class Parent {}\nclass Child extends Parent {}";
    let entities = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        include_str!("../../../../queries/java.scm"),
        "java",
        "/test.java",
        "test-repo",
    )
    .unwrap();
    let child = entities.iter().find(|e| e.name == "Child").unwrap();
    assert!(child.reference_intents.iter().any(|r| matches!(
        r,
        ReferenceIntent::Extends { parent, .. } if parent == "Parent"
    )));
}

#[test]
fn test_extract_entities_java_package_fqn() {
    let source = "package com.example;\n\nclass Foo {}";
    let entities = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        include_str!("../../../../queries/java.scm"),
        "java",
        "/test.java",
        "test-repo",
    )
    .unwrap();
    let foo = entities.iter().find(|e| e.name == "Foo").unwrap();
    assert_eq!(foo.fqn, "com.example.Foo");
}

#[test]
fn test_extract_entities_java_nested_class_package_fqn() {
    let source = "package com.example;\n\nclass Outer {\n    class Inner {}\n}";
    let entities = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        include_str!("../../../../queries/java.scm"),
        "java",
        "/test.java",
        "test-repo",
    )
    .unwrap();
    let inner = entities.iter().find(|e| e.name == "Inner").unwrap();
    assert_eq!(inner.fqn, "com.example.Outer.Inner");
}

fn extract_java(source: &str) -> Vec<ParsedEntity> {
    extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        include_str!("../../../../queries/java.scm"),
        "java",
        "/test.java",
        "test-repo",
    )
    .unwrap()
}

fn fqn_of<'a>(entities: &'a [ParsedEntity], name: &str) -> &'a str {
    &entities.iter().find(|e| e.name == name).unwrap().fqn
}

#[test]
fn test_extract_entities_java_annotated_class_fqn_not_doubled() {
    let source = "package com.example;\n\n@Service\npublic class DefaultLookupService implements LookupService {\n    @Override\n    public Options listOptions() { return null; }\n}";
    let entities = extract_java(source);
    assert_eq!(
        fqn_of(&entities, "DefaultLookupService"),
        "com.example.DefaultLookupService"
    );
    assert_eq!(
        fqn_of(&entities, "listOptions"),
        "com.example.DefaultLookupService.listOptions"
    );
}

#[test]
fn test_extract_entities_java_multiple_annotations_fqn_not_doubled() {
    let source = "package com.example;\n\n@RestController\n@RequiredArgsConstructor\n@RequestMapping(\"/x\")\npublic class LookupController {\n    public void options() {}\n}";
    let entities = extract_java(source);
    assert_eq!(
        fqn_of(&entities, "LookupController"),
        "com.example.LookupController"
    );
    assert_eq!(
        fqn_of(&entities, "options"),
        "com.example.LookupController.options"
    );
}

#[test]
fn test_extract_entities_java_annotated_interface_fqn_not_doubled() {
    let source = "package com.example;\n\n@Repository\npublic interface OrderLedger {\n    Entry appendEntry(Entry e);\n}";
    let entities = extract_java(source);
    assert_eq!(fqn_of(&entities, "OrderLedger"), "com.example.OrderLedger");
    assert_eq!(
        fqn_of(&entities, "appendEntry"),
        "com.example.OrderLedger.appendEntry"
    );
}

#[test]
fn test_extract_entities_java_annotated_nested_class_fqn() {
    let source = "package com.example;\n\n@Service\nclass Outer {\n    @Component\n    static class Inner {}\n}";
    let entities = extract_java(source);
    assert_eq!(fqn_of(&entities, "Outer"), "com.example.Outer");
    assert_eq!(fqn_of(&entities, "Inner"), "com.example.Outer.Inner");
}

/// Issue #75: a record is indexed as a class, with its `implements` clause,
/// and its members keep the record as their enclosing type.
#[test]
fn test_extract_entities_java_record_is_a_class() {
    let source = "package com.qa.rec;\n\n/** A point. */\npublic record Point(double w, double h) implements Shape, Comparable<Point> {\n    public double area() {\n        return w * h;\n    }\n}\n\nclass Holder {\n    record Pair(String k, String v) {}\n}\n";
    let entities = extract_java(source);

    let point = entities.iter().find(|e| e.name == "Point").unwrap();
    assert_eq!(point.kind, EntityKind::Class);
    assert_eq!(point.fqn, "com.qa.rec.Point");
    assert_eq!(point.start_line, 4);
    assert_eq!(point.end_line, 8);
    assert_eq!(implements_interface_names(point), ["Shape", "Comparable"]);
    assert_eq!(fqn_of(&entities, "area"), "com.qa.rec.Point.area");

    let pair = entities.iter().find(|e| e.name == "Pair").unwrap();
    assert_eq!(pair.kind, EntityKind::Class);
    assert_eq!(pair.fqn, "com.qa.rec.Holder.Pair");
    assert_eq!(pair.start_line, 11, "the record's own node, not Holder's");
    assert_eq!(fqn_of(&entities, "Holder"), "com.qa.rec.Holder");
}

#[test]
fn test_extract_entities_kotlin_annotated_class_fqn_not_doubled() {
    let source = "@Service\nclass KService {\n    fun run() {}\n}";
    let entities = extract_entities(
        source,
        tree_sitter_kotlin_ng::LANGUAGE.into(),
        include_str!("../../../../queries/kotlin.scm"),
        "kotlin",
        "/KService.kt",
        "test-repo",
    )
    .unwrap();
    assert_eq!(fqn_of(&entities, "KService"), "KService");
    assert_eq!(fqn_of(&entities, "run"), "KService.run");
}

fn extract_kotlin(source: &str) -> Vec<ParsedEntity> {
    extract_entities(
        source,
        tree_sitter_kotlin_ng::LANGUAGE.into(),
        include_str!("../../../../queries/kotlin.scm"),
        "kotlin",
        "/Config.kt",
        "test-repo",
    )
    .unwrap()
}

/// Issue #39: Kotlin FQNs carry the package, so same-named types in
/// different packages no longer collide.
#[test]
fn test_extract_entities_kotlin_package_fqn() {
    let source = "package com.example.app\n\nclass Config {\n    fun load(): String = \"x\"\n}\n\nobject Registry {\n    fun lookup() {}\n}\n\nfun bootstrap() {}\n";
    let entities = extract_kotlin(source);
    assert_eq!(fqn_of(&entities, "Config"), "com.example.app.Config");
    assert_eq!(fqn_of(&entities, "load"), "com.example.app.Config.load");
    assert_eq!(fqn_of(&entities, "Registry"), "com.example.app.Registry");
    assert_eq!(
        fqn_of(&entities, "lookup"),
        "com.example.app.Registry.lookup"
    );
    assert_eq!(fqn_of(&entities, "bootstrap"), "com.example.app.bootstrap");
}

/// Members record their package-qualified enclosing type, so implicit
/// `this` calls and the CONTAINS auto-link match it by FQN; top-level
/// declarations have none.
/// Issue #115: a member of a nested class is enclosed by the innermost
/// class, and its FQN carries every class around it.
#[test]
fn test_nested_class_members_take_the_innermost_class() {
    let java = extract_java(
        "package qa;\n\npublic class Outer {\n    void top() { }\n\n    static class Worker {\n        void execute() { }\n\n        static class Deep {\n            void dive() { }\n        }\n    }\n}\n",
    );
    let kotlin = extract_kotlin(
        "package qk\n\nclass Outer {\n    fun top() { }\n\n    class Worker {\n        fun execute() { }\n\n        object Deep {\n            fun dive() { }\n        }\n    }\n}\n",
    );
    let python = extract_entities(
        "class Outer:\n    def top(self):\n        pass\n\n    class Worker:\n        def execute(self):\n            pass\n\n        class Deep:\n            def dive(self):\n                pass\n",
        tree_sitter_python::LANGUAGE.into(),
        include_str!("../../../../queries/python.scm"),
        "python",
        "/outer.py",
        "test-repo",
    )
    .unwrap();
    for (entities, package) in [(&java, "qa."), (&kotlin, "qk."), (&python, "")] {
        let shape = |name: &str| {
            let e = entities.iter().find(|e| e.name == name).unwrap();
            (e.fqn.clone(), e.enclosing_class.clone())
        };
        let expect = |fqn: &str, enclosing: Option<&str>| {
            (format!("{package}{fqn}"), enclosing.map(str::to_string))
        };
        assert_eq!(shape("top"), expect("Outer.top", Some("Outer")));
        assert_eq!(shape("Worker"), expect("Outer.Worker", Some("Outer")));
        assert_eq!(
            shape("execute"),
            expect("Outer.Worker.execute", Some("Worker"))
        );
        assert_eq!(shape("Deep"), expect("Outer.Worker.Deep", Some("Worker")));
        assert_eq!(
            shape("dive"),
            expect("Outer.Worker.Deep.dive", Some("Deep"))
        );
    }
    let execute = kotlin.iter().find(|e| e.name == "execute").unwrap();
    assert_eq!(
        execute.enclosing_class_fqn.as_deref(),
        Some("qk.Outer.Worker")
    );
}

#[test]
fn test_extract_entities_kotlin_enclosing_class_fqn() {
    let source = "package com.example.app\n\nclass Config {\n    fun load(): String = \"x\"\n}\n\nfun bootstrap() {}\n";
    let entities = extract_kotlin(source);
    let enclosing = |name: &str| {
        entities
            .iter()
            .find(|e| e.name == name)
            .unwrap()
            .enclosing_class_fqn
            .clone()
    };
    assert_eq!(enclosing("load").as_deref(), Some("com.example.app.Config"));
    assert_eq!(enclosing("Config"), None);
    assert_eq!(enclosing("bootstrap"), None);
}

#[test]
fn test_extract_entities_java_interface_extends() {
    let source = "interface Child extends Parent {}";
    let entities = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        include_str!("../../../../queries/java.scm"),
        "java",
        "/test.java",
        "test-repo",
    )
    .unwrap();
    let child = entities.iter().find(|e| e.name == "Child").unwrap();
    assert!(child.reference_intents.iter().any(|r| matches!(
        r,
        ReferenceIntent::Extends { parent, .. } if parent == "Parent"
    )));
}

#[test]
fn test_extract_entities_java_extends_and_implements() {
    let source = "class Admin extends User implements Serializable, Comparable<Admin> {}";
    let entities = extract_entities(
        source,
        tree_sitter_java::LANGUAGE.into(),
        include_str!("../../../../queries/java.scm"),
        "java",
        "/test.java",
        "test-repo",
    )
    .unwrap();
    let admin = entities.iter().find(|e| e.name == "Admin").unwrap();
    let extends = extends_parent_names(admin);
    let implements = implements_interface_names(admin);
    assert_eq!(extends, ["User"]);
    assert!(implements.contains(&"Serializable"));
    assert!(implements.contains(&"Comparable"));
}

#[test]
fn test_extract_entities_self_type_reference_filtered() {
    let source = "interface Node { next: Node; }";
    let query = "(interface_declaration name: (type_identifier) @interface.name)";

    let result = extract_entities(
        source,
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        query,
        "typescript",
        "test.ts",
        "test_repo",
    );

    assert!(result.is_ok());
    let entities = result.unwrap();
    assert!(!entities.is_empty());
    let node_entity = entities.iter().find(|e| e.name == "Node").unwrap();
    let has_self_ref = node_entity.reference_intents.iter().any(
        |r| matches!(r, ReferenceIntent::TypeReference { type_name, .. } if type_name == "Node"),
    );
    assert!(
        !has_self_ref,
        "Self-referencing TypeReference should be filtered"
    );
}

#[test]
fn test_extract_js_require_alias() {
    let code = "var MyJsAlias = require('./alias_target_js');";
    let result = extract_entities(
        code,
        tree_sitter_javascript::LANGUAGE.into(),
        "(variable_declaration (variable_declarator name: (identifier) @constant.name))",
        "javascript",
        "test.js",
        "test_repo",
    );
    let entities = result.unwrap();
    let entity = entities.iter().find(|e| e.name == "MyJsAlias").unwrap();
    assert_eq!(
        entity.alias_module_path.as_deref(),
        Some("./alias_target_js")
    );
}

#[test]
fn test_extract_ts_import_alias() {
    let code = "import { MyTsTarget as MyTsAlias } from './alias_target_ts';";
    let result = extract_entities(
        code,
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "", // No query needed for imports
        "typescript",
        "test.ts",
        "test_repo",
    );
    let entities = result.unwrap();
    let entity = entities.iter().find(|e| e.name == "MyTsAlias").unwrap();
    assert_eq!(
        entity.alias_module_path.as_deref(),
        Some("./alias_target_ts")
    );
}

// ============================================================
// Markdown section embed_text and end_line tests
// ============================================================
const MARKDOWN_SAMPLE_SOURCE: &str = r#"# Top Level

Intro paragraph under the H1.

## Setup

To get started, configure your environment.

- Install the toolchain
- Verify the install

```bash
cargo --version
```

### Prerequisites

You need a recent rustc.

## Usage

Run the binary to start the service.
"#;

const MARKDOWN_SAMPLE_QUERY: &str = r#"
(document) @markdown.document.name

(section) @markdown.section
"#;

fn parse_markdown_sample_entities() -> Vec<ParsedEntity> {
    let result = extract_entities(
        MARKDOWN_SAMPLE_SOURCE,
        tree_sitter_md::LANGUAGE.into(),
        MARKDOWN_SAMPLE_QUERY,
        "markdown",
        "/test/README.md",
        "test-repo",
    );
    assert!(result.is_ok());
    result.unwrap()
}

#[test]
fn test_extract_entities_markdown_section_body_in_embed_text() {
    let entities = parse_markdown_sample_entities();

    let document = entities
        .iter()
        .find(|e| e.kind == EntityKind::MarkdownDocument)
        .expect("Document entity should be extracted");
    assert_eq!(
        document.name, "test-repo::/test/README.md",
        "MarkdownDocument name should be repo_name::file_path, got: {:?}",
        document.name
    );

    let sections: Vec<_> = entities
        .iter()
        .filter(|e| e.kind == EntityKind::MarkdownSection)
        .collect();
    assert_eq!(
        sections.len(),
        4,
        "expected 4 section entities, got {}",
        sections.len()
    );

    let setup = sections
        .iter()
        .find(|e| e.name == "Setup")
        .expect("Setup section should be extracted");

    assert!(
        setup.embed_text.contains("configure your environment"),
        "Setup embed_text must contain the section's paragraph, got: {:?}",
        setup.embed_text
    );
    assert!(
        setup.embed_text.contains("Install the toolchain"),
        "Setup embed_text must contain the list items"
    );
    assert!(
        setup.embed_text.contains("cargo --version"),
        "Setup embed_text must contain the code block content"
    );

    assert!(
        setup.end_line > setup.start_line,
        "Setup end_line ({}) must extend past start_line ({})",
        setup.end_line,
        setup.start_line,
    );

    assert!(
        !setup.embed_text.contains("Run the binary"),
        "Setup must not bleed into the Usage section's content"
    );

    let prereqs = sections
        .iter()
        .find(|e| e.name == "Prerequisites")
        .expect("Prerequisites section should be extracted");
    assert!(
        prereqs.embed_text.contains("recent rustc"),
        "Prerequisites embed_text must contain its own body"
    );
}

#[test]
fn test_extract_entities_markdown_section_fqn_chain() {
    let entities = parse_markdown_sample_entities();

    let document = entities
        .iter()
        .find(|e| e.kind == EntityKind::MarkdownDocument)
        .expect("Document entity should be extracted");
    assert_eq!(
        document.fqn, "/test/README.md",
        "MarkdownDocument FQN should be the file path, got: {:?}",
        document.fqn
    );

    let sections: Vec<_> = entities
        .iter()
        .filter(|e| e.kind == EntityKind::MarkdownSection)
        .collect();

    let top_level = sections
        .iter()
        .find(|e| e.name == "Top Level")
        .expect("Top Level section should be extracted");
    assert_eq!(
        top_level.fqn, "/test/README.md::Top Level",
        "Top-level section FQN should be file_path::heading, got: {:?}",
        top_level.fqn
    );

    let setup = sections
        .iter()
        .find(|e| e.name == "Setup")
        .expect("Setup section should be extracted");
    assert_eq!(
        setup.fqn, "/test/README.md::Top Level > Setup",
        "Nested H2 FQN should include its H1 ancestor, got: {:?}",
        setup.fqn
    );

    let prereqs = sections
        .iter()
        .find(|e| e.name == "Prerequisites")
        .expect("Prerequisites section should be extracted");
    assert_eq!(
        prereqs.fqn, "/test/README.md::Top Level > Setup > Prerequisites",
        "Nested H3 FQN should include both ancestors, got: {:?}",
        prereqs.fqn
    );

    let usage = sections
        .iter()
        .find(|e| e.name == "Usage")
        .expect("Usage section should be extracted");
    assert_eq!(
        usage.fqn, "/test/README.md::Top Level > Usage",
        "Sibling H2 should have its own chain, not bleed from Setup, got: {:?}",
        usage.fqn
    );
}

fn extract_typescript(source: &str) -> Vec<ParsedEntity> {
    extract_entities(
        source,
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        include_str!("../../../../queries/typescript.scm"),
        "typescript",
        "/CdpPage.ts",
        "test-repo",
    )
    .unwrap()
}

fn names_of_kind(entities: &[ParsedEntity], kind: EntityKind) -> Vec<&str> {
    let mut names: Vec<&str> = entities
        .iter()
        .filter(|e| e.kind == kind)
        .map(|e| e.name.as_str())
        .collect();
    names.sort_unstable();
    names
}

/// Issue #41: a `const` / `let` declared inside a method, function or arrow
/// body is a local variable, not a member: it must not become a constant
/// named `Class.local` that captures `this.local()` calls. Module-level
/// constants, class fields and local function definitions stay indexed.
#[test]
fn test_extract_entities_typescript_skips_function_locals() {
    let source = r#"
export const TOP = 42;

export class CdpPage extends Page {
  timeout = 30;

  async deleteCookie(name: string): Promise<void> {
    const pageURL = this.url();
    const url = new URL(pageURL);
    let count = 0;
    const helper = (n: number) => n + 1;
    helper(count);
  }
}

function topLevel() {
  const local = 1;
  return local;
}

export const handler = () => {
  const inner = 2;
  return inner;
};
"#;
    let entities = extract_typescript(source);
    assert_eq!(
        names_of_kind(&entities, EntityKind::Constant),
        vec!["TOP", "handler", "timeout"]
    );
    assert!(
        entities.iter().all(|e| e.fqn != "CdpPage.url"),
        "no class-scoped local: {:?}",
        entities.iter().map(|e| &e.fqn).collect::<Vec<_>>()
    );
    assert!(names_of_kind(&entities, EntityKind::Function).contains(&"helper"));
    let delete_cookie = entities.iter().find(|e| e.name == "deleteCookie").unwrap();
    assert!(
        delete_cookie
            .reference_intents
            .iter()
            .any(|i| matches!(i, ReferenceIntent::Call { method, .. } if method == "url")),
        "the method keeps the calls of its locals' initializers"
    );
}

/// The JavaScript grammar shares the rule: locals of a method or a callback
/// are not constants, module-level ones are.
#[test]
fn test_extract_entities_javascript_skips_function_locals() {
    let source = r#"
const CONFIG = { retries: 3 };

class Page {
  goto() {
    const url = "x";
    return url;
  }
}

app.get("/", function (req, res) {
  const user = "u";
  res.send(user);
});
"#;
    let entities = extract_entities(
        source,
        tree_sitter_javascript::LANGUAGE.into(),
        include_str!("../../../../queries/javascript.scm"),
        "javascript",
        "/page.js",
        "test-repo",
    )
    .unwrap();
    assert_eq!(
        names_of_kind(&entities, EntityKind::Constant),
        vec!["CONFIG"]
    );
}

/// Issue #45: every Java/Kotlin entity carries its file's package and
/// imports. Static imports name members, not types, and are kept apart
/// (issue #80); a Kotlin `as` alias becomes the local name.
#[test]
fn test_extract_entities_jvm_import_scope() {
    let java = extract_java(
        "package com.app;\n\nimport com.b.Config;\nimport com.c.*;\nimport static com.d.Util.helper;\nimport static com.e.Paths.*;\n\nclass App {\n    void run() {}\n}\n",
    );
    let scope = java
        .iter()
        .find(|e| e.name == "run")
        .and_then(|e| e.import_scope.clone())
        .expect("Java import scope");
    assert_eq!(
        *scope,
        crate::models::ImportScope {
            package: Some("com.app".to_string()),
            imports: vec![("Config".to_string(), "com.b.Config".to_string())],
            wildcards: vec!["com.c".to_string()],
            static_imports: vec![("helper".to_string(), "com.d.Util.helper".to_string())],
            static_wildcards: vec!["com.e.Paths".to_string()],
            ..Default::default()
        }
    );

    let kotlin = extract_kotlin(
        "package com.app\n\nimport com.b.Config\nimport com.b.Source as BSource\nimport com.c.*\n\nclass App {\n    fun run() {}\n}\n",
    );
    let scope = kotlin
        .iter()
        .find(|e| e.name == "App")
        .and_then(|e| e.import_scope.clone())
        .expect("Kotlin import scope");
    assert_eq!(
        *scope,
        crate::models::ImportScope {
            package: Some("com.app".to_string()),
            imports: vec![
                ("Config".to_string(), "com.b.Config".to_string()),
                ("BSource".to_string(), "com.b.Source".to_string()),
            ],
            wildcards: vec!["com.c".to_string()],
            ..Default::default()
        }
    );
}

/// JavaScript/TypeScript import scopes retain local module bindings for
/// receiverless call resolution (issue #48).
#[test]
fn test_extract_entities_typescript_module_import_scope() {
    let entities = extract_typescript(
        "import { helper as run } from './helpers';\nimport DefaultTool from './tool';\nexport function invoke() { run(); }\n",
    );
    let scope = entities
        .iter()
        .find(|entity| entity.name == "invoke")
        .and_then(|entity| entity.import_scope.clone())
        .expect("TypeScript module import scope");
    assert!(scope.imports.is_empty());
    assert!(scope.wildcards.is_empty());
    assert_eq!(
        scope.module_sources_of("run").collect::<Vec<_>>(),
        ["./helpers"]
    );
    assert_eq!(
        scope.module_sources_of("DefaultTool").collect::<Vec<_>>(),
        ["./tool"]
    );
}

/// Each module binding of an ES module or a CommonJS file keeps the module
/// it is imported from, so a bare call binds into that module (issue #140).
#[test]
fn test_extract_entities_javascript_module_sources() {
    let entities = extract_entities(
        "import { helper } from \"./a.js\";\nconst { other, raw: alias } = require('./b');\nconst whole = require('../c.js');\nexport function useA() {\n  return helper() + other() + alias() + whole();\n}\n",
        tree_sitter_javascript::LANGUAGE.into(),
        include_str!("../../../../queries/javascript.scm"),
        "javascript",
        "src/esm.js",
        "test-repo",
    )
    .unwrap();
    let scope = entities
        .iter()
        .find(|entity| entity.name == "useA")
        .and_then(|entity| entity.import_scope.clone())
        .expect("JavaScript module import scope");
    let sources = |name: &str| scope.module_sources_of(name).collect::<Vec<_>>();
    assert_eq!(sources("helper"), ["./a.js"]);
    assert_eq!(sources("other"), ["./b"]);
    assert_eq!(sources("alias"), ["./b"]);
    assert_eq!(sources("whole"), ["../c.js"]);
    assert_eq!(scope.module_sources.len(), 4);
}

/// A renaming import records the name its module exports the binding as:
/// ES `as`, a CommonJS destructuring pair, with a default value or a quoted
/// key (issue #149), `default` for a default import (issue #230) and `*` for
/// a name of the module itself. A plain or nested binding renames nothing.
#[test]
fn test_extract_entities_javascript_renamed_imports() {
    let entities = extract_entities(
        "import { helper as h, plain, same as same } from \"./a.js\";\nimport def from './d.js';\nimport * as ns from './n.js';\nconst { helper: hh, 'quoted': q, withDefault: wd = null, nested: { inner } } = require('./a');\nconst whole = require('./w');\nexport function useAll() {\n  return h() + plain() + hh() + q() + wd() + inner() + def() + ns.x() + whole() + same();\n}\n",
        tree_sitter_javascript::LANGUAGE.into(),
        include_str!("../../../../queries/javascript.scm"),
        "javascript",
        "src/alias.js",
        "test-repo",
    )
    .unwrap();
    let scope = entities
        .iter()
        .find(|entity| entity.name == "useAll")
        .and_then(|entity| entity.import_scope.clone())
        .expect("JavaScript module import scope");
    assert_eq!(
        scope.imported_names,
        [
            ("def", "default"),
            ("h", "helper"),
            ("hh", "helper"),
            ("ns", "*"),
            ("q", "quoted"),
            ("wd", "withDefault"),
            ("whole", "*")
        ]
        .map(|(local, original)| (local.to_string(), original.to_string()))
    );
    for local in ["plain", "same", "inner"] {
        assert_eq!(scope.imported_name_of(local), None, "{local}");
    }
    assert_eq!(scope.module_sources_of("hh").collect::<Vec<_>>(), ["./a"]);
    assert_eq!(
        scope.module_sources_of("inner").collect::<Vec<_>>(),
        ["./a"]
    );
}

/// tree-sitter-kotlin-ng parses the annotations of some top-level classes
/// as an expression before the class; they are still the class's
/// decorators, arguments included (issue #33).
#[test]
fn test_extract_entities_kotlin_class_annotations_before_declaration() {
    let entities = extract_kotlin(
        "package a\n\n@RestController\n@RequestMapping(\"/api/article\")\nclass ArticleController(private val repo: Repo) {\n    @GetMapping(\"/{slug}\")\n    fun findOne(@PathVariable slug: String) = repo.find(slug)\n}\n",
    );
    let class = entities
        .iter()
        .find(|e| e.name == "ArticleController")
        .unwrap();
    assert_eq!(
        class.decorators,
        vec!["@RestController", "@RequestMapping(\"/api/article\")"]
    );
}

/// `kind fqn signature` of the entities of one file, but for those of its
/// module, in source order.
fn declared(path: &str, source: &str) -> Vec<String> {
    let mut entities = parse_repo(&[(path, source)]);
    entities.retain(|entity| entity.name != "<module>");
    entities.sort_by_key(|entity| (entity.start_line, entity.kind.to_string()));
    entities
        .iter()
        .map(|entity| {
            let signature = entity.signature.as_deref().unwrap_or_default();
            format!("{} {}{signature}", entity.kind, entity.fqn)
        })
        .collect()
}

/// A function or a class written as an expression is indexed under the name
/// it is bound to, whatever its form, `default` for a default export without
/// one. A TypeScript function bound to a variable is a constant too.
#[test]
fn functions_and_classes_bound_to_a_name_are_indexed() {
    let source = "const twice = x => x * 2;
const thrice = (x) => x * 3;
let quad = function (x) { return x * 4; };
var walk = function* (x) { yield x; };
const Repo = class { find() {} };
exports.run = function (x) { return x; };
exports.stop = async x => x;
module.exports.Store = class extends Repo { save() {} };
const first = list[0], second = (1, 2);
let unset;
list.each(x => x);
app.handler = () => 1;
";
    let functions = [
        "function twice(x)",
        "function thrice(x)",
        "function quad(x)",
        "function walk(x)",
        "class Repo",
        "method Repo.find()",
        "function run(x)",
        "function stop(x)",
        "class Store",
        "method Store.save()",
        "constant first",
        "constant second",
    ];
    assert_eq!(declared("app.js", source), functions);

    let mut with_constants = Vec::new();
    for entity in functions {
        let bound = ["twice", "thrice", "quad", "walk"]
            .into_iter()
            .find(|name| entity == format!("function {name}(x)"));
        with_constants.extend(bound.map(|name| format!("constant {name}")));
        with_constants.push(entity.to_string());
    }
    with_constants.push("constant unset".to_string());
    assert_eq!(declared("app.ts", source), with_constants);

    for (source, expected) in [
        (
            "export default (a, b) => a;",
            vec!["function default(a, b)"],
        ),
        ("export default a => a;", vec!["function default(a)"]),
        (
            "export default async function (a) {}",
            vec!["function default(a)"],
        ),
        ("export default function run(a) {}", vec!["function run(a)"]),
        (
            "export default class extends Base { run() {} }",
            vec!["class default", "method default.run()"],
        ),
        ("module.exports = () => 1;", vec!["function default()"]),
        (
            "module.exports = function run() {};",
            vec!["function run()"],
        ),
        (
            "module.exports = class Repo { run() {} };",
            vec!["class Repo", "method Repo.run()"],
        ),
    ] {
        for file in ["app.js", "app.ts"] {
            assert_eq!(declared(file, source), expected, "{file}: {source}");
        }
    }
}

/// Each variable of a declaration makes the calls of its own value.
#[test]
fn a_declaration_of_several_variables_gives_each_its_calls() {
    let source = "const a = open(1), b = () => close(2), c = 3;\n";
    for file in ["app.js", "app.ts"] {
        let entities = parse_repo(&[(file, source)]);
        for (name, expected) in [("a", vec!["open"]), ("b", vec!["close"]), ("c", vec![])] {
            for entity in entities.iter().filter(|entity| entity.name == name) {
                let calls: Vec<&str> = entity
                    .reference_intents
                    .iter()
                    .filter_map(|intent| match intent {
                        ReferenceIntent::Call { method, .. } => Some(method.as_str()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(calls, expected, "{file}: {} {name}", entity.kind);
            }
        }
    }
}

/// The entities of `source` that have documentation, with it: `run: Doc.`.
fn documented(file: &str, source: &str) -> Vec<String> {
    let mut entities = parse_repo(&[(file, source)]);
    entities.sort_by_key(|entity| entity.start_line);
    entities
        .iter()
        .filter_map(|entity| {
            let doc = entity.docstring.as_deref()?.replace('\n', "|");
            Some(format!("{}: {}", entity.name, doc.trim_matches('|')))
        })
        .collect()
}

/// The documentation of a declaration is what is written before all of it:
/// its keywords and its decorators.
#[test]
fn documentation_is_found_before_the_whole_declaration() {
    for (file, source, expected) in [
        (
            "a.ts",
            "// License.
import { x } from './x';
/** Doc of open. */
export function open() {}
/** Doc of close. */
export const close = () => 1;
/** Doc of Repo. */
@Injectable()
export class Repo {
  /** Doc of find. */
  @Memo()
  find() {} // Trails find.
  save() {}
}
@Injectable()
/** Doc of Store. */
export default abstract class Store {}
const a = 1; // Trails a.
const b = 2;
/** Doc of c. */ const c = 3;
",
            vec![
                "open: Doc of open.",
                "close: Doc of close.",
                "close: Doc of close.",
                "Repo: Doc of Repo.",
                "find: Doc of find.",
                "Store: Doc of Store.",
                "c: Doc of c.",
            ],
        ),
        (
            "a.js",
            "/** Doc of run. */
exports.run = function () {};
/** Doc of the module. */
module.exports = () => 1;
/** Doc of open. */
export async function open() {}
",
            vec![
                "run: Doc of run.",
                "default: Doc of the module.",
                "open: Doc of open.",
            ],
        ),
    ] {
        assert_eq!(documented(file, source), expected, "{file}");
    }
}

/// So is it before its attributes, its annotations and its template
/// parameters, or in the body of a Python one.
#[test]
fn documentation_is_found_before_attributes_and_in_bodies() {
    for (file, source, expected) in [
        (
            "src/lib.rs",
            "//! Doc of the crate.
/// Doc of Item.
/// Second line.
#[derive(Debug, Clone)]
pub struct Item;
impl Item {
    /// Doc of run.
    #[inline] // why
    #[must_use]
    pub fn run(&self) {}
}
/// Doc of LIMIT.
#[allow(dead_code)]
/// Third line.
const LIMIT: u8 = 1; // Trails LIMIT.
const OTHER: u8 = 2;
",
            vec![
                "Item: Doc of Item.|Second line.",
                "run: Doc of run.",
                "LIMIT: Doc of LIMIT.|Third line.",
            ],
        ),
        (
            "a.hpp",
            "/// Doc of Stack.
template <typename T>
class Stack {
public:
  /// Doc of push.
  template <typename U>
  void push(U value) {}
};
#define LIMIT 3
/// Doc of size.
int size() { return LIMIT; }
",
            vec![
                "Stack: Doc of Stack.",
                "push: Doc of push.",
                "size: Doc of size.",
            ],
        ),
        (
            "a.kt",
            "package qa

/** Doc of top. */
@JvmName(\"x\")
fun top() {}
",
            vec!["top: Doc of top."],
        ),
        (
            "a.py",
            "# Comment of run.
@decorated
def run():
    # Not the docstring.
    \"\"\"Doc of run.

    Second line.
    \"\"\"

class Repo:
    # Comment of find.
    def find(self):
        'Doc of find.'

    def save(self):
        print('No doc.')
",
            vec![
                "run: Doc of run.||Second line.|Comment of run.",
                "find: Doc of find.|Comment of find.",
            ],
        ),
    ] {
        assert_eq!(documented(file, source), expected, "{file}");
    }
}

/// The comments of a file, of a section or of what is above are none of a
/// declaration: an empty line parts them from its own.
#[test]
fn a_comment_apart_is_no_documentation() {
    for (file, source, expected) in [
        (
            "a.js",
            "/** About the file. */

/** Doc of open. */
function open() {}

// ---- Section ----

// Doc of close,
// on two lines.
function close() {}

/** Doc of stop. */

function stop() {}

/** Of nothing. */


function run() {}
",
            vec![
                "open: Doc of open.",
                "close: Doc of close,|on two lines.",
                "stop: Doc of stop.",
            ],
        ),
        (
            "a.ts",
            "/*
 * Copyright 2026 The Authors. Licensed under the MIT license.
 */

export class Repo {}
",
            vec![],
        ),
        (
            "a.py",
            "#!/usr/bin/env python3
# SPDX-License-Identifier: MIT

def run():
    pass

# Copies the copyright line.
def copy():
    pass
",
            vec!["copy: Copies the copyright line."],
        ),
        (
            "src/lib.rs",
            "// Copyright 2026 The Authors.

/// Doc of run.
pub fn run() {}
",
            vec!["run: Doc of run."],
        ),
    ] {
        assert_eq!(documented(file, source), expected, "{file}");
    }
}

/// A macro of C ends with its line break, on the line it is written on.
#[test]
fn an_entity_ends_on_its_last_line() {
    let source =
        "#define MAX 3\n#define ADD(a, b) \\\n  ((a) + (b))\nint run() {\n  return MAX;\n}\n";
    let mut entities = parse_repo(&[("a.c", source)]);
    entities.sort_by_key(|entity| entity.start_line);
    let lines: Vec<(&str, usize, usize)> = entities
        .iter()
        .map(|entity| (entity.name.as_str(), entity.start_line, entity.end_line))
        .collect();
    assert_eq!(lines, [("MAX", 1, 1), ("ADD", 2, 3), ("run", 4, 6)]);
}
