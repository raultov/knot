; queries/objc.scm
;
; Objective-C is given to the C++ grammar written as C++
; (src/pipeline/parser/languages/cpp/objc/text.rs). An `@interface`, a category
; and a `@protocol` are classes, a method is a function.
;
; The handler finds what each capture declares, with its name and its scopes
; (src/pipeline/parser/languages/cpp/declarations.rs).

(namespace_definition name: (_) @cpp_namespace.name)
; --- namespace fs = std::filesystem; ---
(namespace_alias_definition name: (_) @cpp_namespace_alias.name)

; --- Types, where they are defined: `struct point *p` only names one ---
(class_specifier name: (_) @cpp_type.name body: (_))
(struct_specifier name: (_) @cpp_type.name body: (_))
(union_specifier name: (_) @cpp_type.name body: (_))
(enum_specifier name: (_) @cpp_type.name body: (_))

; --- typedef struct { ... } point; ---
(type_definition
  type: [(class_specifier body: (_)) (struct_specifier body: (_)) (union_specifier body: (_)) (enum_specifier body: (_))]
  declarator: (type_identifier) @cpp_typedef.name)

; --- Functions and methods, declared or defined, whatever they return:
;     `char **names()`, `eng::Motor &Motor::self()`, `~Pump()`. A pointer to a
;     function, a parameter and a local variable are none ---
(function_declarator) @objc_function.name
(operator_cast) @objc_function.name

(preproc_include path: (_) @preproc.include)
(preproc_def name: (identifier) @preproc.macro)
; --- Function-like macros: #define SQUARE(x) ((x) * (x)) ---
(preproc_function_def name: (identifier) @preproc.macro)

; --- @property (nonatomic) int speed, power; ---
(field_declaration declarator: (_) @objc_property)
