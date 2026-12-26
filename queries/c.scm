; queries/c.scm
;
; The handler finds what each capture declares, with its name
; (src/pipeline/parser/languages/cpp/declarations.rs).

; --- Types, where they are defined: `struct point *p` only names one ---
(struct_specifier name: (_) @cpp_type.name body: (_))
(union_specifier name: (_) @cpp_type.name body: (_))
(enum_specifier name: (_) @cpp_type.name body: (_))

; --- typedef struct { ... } point; ---
(type_definition
  type: [(struct_specifier body: (_)) (union_specifier body: (_)) (enum_specifier body: (_))]
  declarator: (type_identifier) @cpp_typedef.name)

; --- Function definitions, whatever they return: `char **names(void) {}` ---
(function_declarator) @c_function.name

; --- Those a macro writes the start of: `TEST(suite, name) { ... }` ---
(function_definition
  type: (type_identifier) @c_function.name
  declarator: (parenthesized_declarator))

; --- Those without a type: `main() { ... }` (cpp/gaps.rs) ---
(function_definition
  type: (type_identifier) @c_function.name
  declarator: (identifier))

(preproc_include path: (_) @preproc.include)
(preproc_def name: (identifier) @preproc.macro)
; --- Function-like macros: #define SQUARE(x) ((x) * (x)) ---
(preproc_function_def name: (identifier) @preproc.macro)
