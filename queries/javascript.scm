; ============================================================
; Built-in Tree-sitter extraction queries for JavaScript / Node.js.
;
; Capture names drive the parser in src/pipeline/parser.rs:
;   @class.name      — name node of a class declaration
;   @method.name     — name node of a method definition
;   @function.name   — name node of a function declaration
;   @constant.name   — name node of a top-level const or class field
;   @signature       — parameter list node
;   @doc             — comment node immediately preceding the declaration
;   @class.extends   — parent class in extends clause
;
; Override this file by placing a custom javascript.scm in the directory
; pointed to by --custom-queries-path / KNOT_CUSTOM_QUERIES_PATH.
; ============================================================

; --- Class declarations ---
(class_declaration
  name: (identifier) @class.name)

; --- Class inheritance (extends clause) ---
; In JavaScript, the class_heritage node contains the parent class directly
; This is handled dynamically in Rust for now
(class_declaration
  (class_heritage
    (identifier) @class.extends))

; --- Method definitions (inside class bodies) ---
; Matches: run() {}; *walk() {}; #sync() {}
(method_definition
  name: [(property_identifier) (private_property_identifier)] @method.name
  parameters: (formal_parameters) @signature)

; --- Top-level function declarations ---
(function_declaration
  name: (identifier) @function.name
  parameters: (formal_parameters) @signature)

; Matches: function* walk() {}; async function* walk() {}
(generator_function_declaration
  name: (identifier) @function.name
  parameters: (formal_parameters) @signature)

; --- Functions and classes written as expressions ---
; Matches: const foo = () => {}; let bar = x => x; var baz = function* () {};
;          exports.foo = function () {}; module.exports = class {}; export default () => {}
; Indexed under the name they are bound to, `default` for a default export without one.
(variable_declarator
  value: [(arrow_function) (function_expression) (generator_function)] @function.value)

(assignment_expression
  right: [(arrow_function) (function_expression) (generator_function)] @function.value)

(export_statement
  value: [(arrow_function) (function_expression) (generator_function)] @function.value)

; One an object holds, or a prototype is given: { open: () => {} }; Pump.prototype.start = function () {}
(pair
  value: [(arrow_function) (function_expression) (generator_function)] @function.value)

; One of the values an export is chosen from: module.exports = Object.is || function () {}
(binary_expression
  [(arrow_function) (function_expression)] @function.value)

(ternary_expression
  [(arrow_function) (function_expression)] @function.value)

(parenthesized_expression
  [(arrow_function) (function_expression)] @function.value)

(variable_declarator value: (class) @class.value)
(assignment_expression right: (class) @class.value)
(export_statement value: (class) @class.value)

; --- Top-level constant declarations (const, let, var) ---
; Matches: const FOO = 42; let CONFIG = {}; var NAME = "value";
; A declaration whose value is a function or a class is indexed as one, above.
(variable_declarator
  name: (identifier) @constant.name
  value: (_))

; const { use: useLanguage, provider: Provider } = createContext(); const [store, setStore] = createStore();
; Each name is a constant. What a module is destructured into are imports.
(variable_declarator
  name: (object_pattern [
    (shorthand_property_identifier_pattern) @constant.name
    (object_assignment_pattern left: (shorthand_property_identifier_pattern) @constant.name)
    (pair_pattern value: (identifier) @constant.name)
    (pair_pattern value: (assignment_pattern left: (identifier) @constant.name))
    (rest_pattern (identifier) @constant.name)])
  value: (_))

(variable_declarator
  name: (array_pattern [
    (identifier) @constant.name
    (assignment_pattern left: (identifier) @constant.name)
    (rest_pattern (identifier) @constant.name)])
  value: (_))

; --- Class fields ---
; Matches: count = 0; static limit = 10; onTick = () => 1; #hidden = 1
(field_definition
  property: [(property_identifier) (private_property_identifier)] @constant.name)

; --- Method and function invocations (call expressions) ---
; Matches: this.method(), object.method(), Class.method(), localCall()
;
; Pattern 1: Calls with a receiver via member_expression (e.g., this.foo(), obj.bar(), Class.baz())
(call_expression
  function: (member_expression
    object: (this) @call.receiver
    property: (property_identifier) @call.method))

(call_expression
  function: (member_expression
    object: (identifier) @call.receiver
    property: (property_identifier) @call.method))

; Pattern 2: Direct function/method calls without receiver (e.g., localCall())
(call_expression
  function: (identifier) @call.method)

; --- Object creation (Instantiation) ---
; Matches patterns like: new MyClass()
(new_expression
  constructor: (identifier) @call.method)

; --- CommonJS require() calls ---
; Matches: require('module') or require("module")
(call_expression
  function: (identifier) @call.method
  arguments: (arguments
    (string) @call.argument))

; --- Module.exports assignments ---
; Matches: module.exports = ...
(assignment_expression
  left: (member_expression
    object: (identifier) @call.receiver
    property: (property_identifier) @call.method)
  right: (_))

; ============================================================
; Phase 4: Cross-Language References (DOM and CSS)
; ============================================================

; --- DOM Element References ---
; Matches: document.getElementById('element-id')
; Captures both the method name and the string argument
(call_expression
  function: (member_expression
    object: (member_expression
      object: (identifier) @dom.receiver
      property: (property_identifier) @dom.method)
    property: (property_identifier) @dom.action)
  arguments: (arguments
    (string) @dom.element_id))

; Shorter form: element.getElementById() without nested member_expression
(call_expression
  function: (member_expression
    object: (identifier) @dom.receiver
    property: (property_identifier) @dom.action)
  arguments: (arguments
    (string) @dom.element_id))

; --- CSS Class Manipulations ---
; Matches: element.classList.add('class-name')
(call_expression
  function: (member_expression
    object: (member_expression
      object: (identifier) @css.receiver
      property: (property_identifier) @css.classList)
    property: (property_identifier) @css.method)
  arguments: (arguments
    (string) @css.class_name))

; --- CSS Class Assignments ---
; Matches: element.className = 'new-class' or element.className = "new-class"
(assignment_expression
  left: (member_expression
    object: (identifier) @css.receiver
    property: (property_identifier) @css.className)
  right: (string) @css.class_assignment)
