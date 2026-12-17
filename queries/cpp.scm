; queries/cpp.scm
(namespace_definition name: (namespace_identifier) @cpp_namespace.name)
(class_specifier name: (type_identifier) @cpp_class.name)
(struct_specifier name: (type_identifier) @c_struct.name)

; --- Function definitions: direct function_declarator ---
(function_definition 
  declarator: (function_declarator declarator: (identifier) @cpp_method.name)
)
(function_definition 
  declarator: (function_declarator declarator: (field_identifier) @cpp_method.name)
)
(function_definition 
  declarator: (function_declarator declarator: (operator_name) @cpp_method.name)
)

; --- Function definitions: reference return type (String&) ---
(function_definition 
  declarator: (reference_declarator (function_declarator declarator: (identifier) @cpp_method.name))
)
(function_definition 
  declarator: (reference_declarator (function_declarator declarator: (field_identifier) @cpp_method.name))
)
(function_definition 
  declarator: (reference_declarator (function_declarator declarator: (operator_name) @cpp_method.name))
)

; --- Function definitions: pointer return type (String*) ---
(function_definition 
  declarator: (pointer_declarator (function_declarator declarator: (identifier) @cpp_method.name))
)
(function_definition 
  declarator: (pointer_declarator (function_declarator declarator: (field_identifier) @cpp_method.name))
)
(function_definition 
  declarator: (pointer_declarator (function_declarator declarator: (operator_name) @cpp_method.name))
)

; --- Qualified names at any depth (Motor::start, eng::Motor::stop,
;     a::b::C::D::run, Pump::~Pump), under any return declarator: the
;     handler takes the innermost name (issues #111, #157) ---
(function_definition
  declarator: (function_declarator declarator: (qualified_identifier) @cpp_method.qualified)
)
(function_definition
  declarator: (reference_declarator (function_declarator declarator: (qualified_identifier) @cpp_method.qualified))
)
(function_definition
  declarator: (pointer_declarator (function_declarator declarator: (qualified_identifier) @cpp_method.qualified))
)
(function_definition
  declarator: (pointer_declarator (pointer_declarator (function_declarator declarator: (qualified_identifier) @cpp_method.qualified)))
)
(declaration
  declarator: (function_declarator declarator: (qualified_identifier) @cpp_method.qualified)
)
(declaration
  declarator: (reference_declarator (function_declarator declarator: (qualified_identifier) @cpp_method.qualified))
)
(declaration
  declarator: (pointer_declarator (function_declarator declarator: (qualified_identifier) @cpp_method.qualified))
)
(declaration
  declarator: (pointer_declarator (pointer_declarator (function_declarator declarator: (qualified_identifier) @cpp_method.qualified)))
)
(field_declaration
  declarator: (function_declarator declarator: (qualified_identifier) @cpp_method.qualified)
)
(field_declaration
  declarator: (reference_declarator (function_declarator declarator: (qualified_identifier) @cpp_method.qualified))
)
(field_declaration
  declarator: (pointer_declarator (function_declarator declarator: (qualified_identifier) @cpp_method.qualified))
)
(field_declaration
  declarator: (pointer_declarator (pointer_declarator (function_declarator declarator: (qualified_identifier) @cpp_method.qualified)))
)

; --- Destructors declared or defined in their class (~Pump();) (issue #157) ---
(function_definition
  declarator: (function_declarator declarator: (destructor_name) @cpp_method.name)
)
(declaration
  declarator: (function_declarator declarator: (destructor_name) @cpp_method.name)
)
(field_declaration
  declarator: (function_declarator declarator: (destructor_name) @cpp_method.name)
)

; --- Declarations (no body): direct ---
(declaration
  declarator: (function_declarator declarator: (identifier) @cpp_method.name)
)
(declaration
  declarator: (function_declarator declarator: (field_identifier) @cpp_method.name)
)
(declaration
  declarator: (function_declarator declarator: (operator_name) @cpp_method.name)
)

; --- Declarations (no body): reference return ---
(declaration
  declarator: (reference_declarator (function_declarator declarator: (identifier) @cpp_method.name))
)
(declaration
  declarator: (reference_declarator (function_declarator declarator: (field_identifier) @cpp_method.name))
)
(declaration
  declarator: (reference_declarator (function_declarator declarator: (operator_name) @cpp_method.name))
)

; --- Declarations (no body): pointer return ---
(declaration
  declarator: (pointer_declarator (function_declarator declarator: (identifier) @cpp_method.name))
)
(declaration
  declarator: (pointer_declarator (function_declarator declarator: (field_identifier) @cpp_method.name))
)
(declaration
  declarator: (pointer_declarator (function_declarator declarator: (operator_name) @cpp_method.name))
)

; --- Field declarations (methods in class body with no body) ---
(field_declaration
  declarator: (function_declarator declarator: (identifier) @cpp_method.name)
)
(field_declaration
  declarator: (function_declarator declarator: (field_identifier) @cpp_method.name)
)
(field_declaration
  declarator: (function_declarator declarator: (operator_name) @cpp_method.name)
)

; --- Function definitions: pointer-to-pointer return (char **) ---
(function_definition
  declarator: (pointer_declarator (pointer_declarator (function_declarator declarator: (identifier) @cpp_method.name)))
)
(function_definition
  declarator: (pointer_declarator (pointer_declarator (function_declarator declarator: (field_identifier) @cpp_method.name)))
)
(function_definition
  declarator: (pointer_declarator (pointer_declarator (function_declarator declarator: (operator_name) @cpp_method.name)))
)

; --- Declarations (no body): pointer-to-pointer return (char **) ---
(declaration
  declarator: (pointer_declarator (pointer_declarator (function_declarator declarator: (identifier) @cpp_method.name)))
)
(declaration
  declarator: (pointer_declarator (pointer_declarator (function_declarator declarator: (field_identifier) @cpp_method.name)))
)
(declaration
  declarator: (pointer_declarator (pointer_declarator (function_declarator declarator: (operator_name) @cpp_method.name)))
)

; --- Field declarations: pointer-to-pointer return (char **) ---
(field_declaration
  declarator: (pointer_declarator (pointer_declarator (function_declarator declarator: (identifier) @cpp_method.name)))
)
(field_declaration
  declarator: (pointer_declarator (pointer_declarator (function_declarator declarator: (field_identifier) @cpp_method.name)))
)
(field_declaration
  declarator: (pointer_declarator (pointer_declarator (function_declarator declarator: (operator_name) @cpp_method.name)))
)

(preproc_include path: (_) @preproc.include)
(preproc_def name: (identifier) @preproc.macro)
; --- Function-like macros: #define SQUARE(x) ((x) * (x)) ---
(preproc_function_def name: (identifier) @preproc.macro)
