; ============================================================
; Built-in Tree-sitter extraction queries for Java.
;
; Capture names drive the parser in src/pipeline/parse.rs:
;   @class.name      — name node of a class declaration
;   @interface.name  — name node of an interface declaration
;   @method.name     — name node of a method declaration
;   @constant.name   — name node of a field declaration with static and final modifiers
;   @enum.name       — name node of an enum declaration
;   @signature       — full method declarator text (name + params)
;   @doc             — block_comment immediately preceding the node
;
; Override this file by placing a custom java.scm in the directory
; pointed to by --custom-queries-path / KNOT_CUSTOM_QUERIES_PATH.
; ============================================================

; --- Class declarations ---
; Captures the class name. Comments are handled dynamically in Rust.
(class_declaration
  name: (identifier) @class.name)

; --- Record declarations (Java 16+) ---
; Indexed as classes: their `implements` clause and members take part in
; type linking like a class's.
(record_declaration
  name: (identifier) @class.name)

; --- Interface declarations ---
(interface_declaration
  name: (identifier) @interface.name)

; --- Annotation type declarations (`public @interface CacheEvict`) ---
; Indexed as interfaces, which annotation types are.
(annotation_type_declaration
  name: (identifier) @interface.name)

; --- Method declarations ---
; Captures name and full declarator (signature). Comments are handled dynamically in Rust.
(method_declaration
  name: (identifier) @method.name
  parameters: (formal_parameters) @signature)

; --- Java constants (static final fields) ---
; Note: Capturing by structure alone is complex in Java Tree-sitter
; Constants are typically named ALL_CAPS and will be detected via semantic
; analysis. For now, we skip auto-capture and focus on other entity types.

; --- Enum declarations ---
(enum_declaration
  name: (identifier) @enum.name)

; --- Method invocations ---
; Captures method calls with optional receiver (object or class name).
; Matches patterns like: method(), this.method(), object.method(), Class.method()
(method_invocation
  object: (identifier) @call.receiver
  "."
  name: (identifier) @call.method)

(method_invocation
  object: (this) @call.receiver
  "."
  name: (identifier) @call.method)

(method_invocation
  name: (identifier) @call.method)

; --- Object creation (Instantiation) ---
; Matches patterns like: new MyClass()
(object_creation_expression
  type: (type_identifier) @call.method)

; --- Package declarations ---
(package_declaration
  [(identifier) (scoped_identifier)] @package.name)

; --- Class inheritance ---
(class_declaration
  superclass: (superclass
    [(type_identifier) (scoped_type_identifier) (generic_type)] @class.extends))

(class_declaration
  interfaces: (super_interfaces
    (type_list
      [(type_identifier) (scoped_type_identifier) (generic_type)] @class.implements)))

; --- Interface inheritance ---
(interface_declaration
  (extends_interfaces
    (type_list
      [(type_identifier) (scoped_type_identifier) (generic_type)] @interface.extends)))
