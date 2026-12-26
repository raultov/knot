//! The references the code of a C or C++ file makes: the functions it calls,
//! the objects it creates, the types it names and the macros it uses.
//!
//! A type is named by its path without template arguments, which name types of
//! their own: `std::map<Key, Value>` is `std::map`, `Key` and `Value`. A
//! function called by its name alone has no receiver. One called by a path has
//! the scope it is read from, which ends as [`GLOBAL_RECEIVER`] does so that it
//! is no value: `eng::` for `eng::start()`, `::` for `::open()`.

use tree_sitter::Node;

use super::arguments::arguments;
use super::declarations::{declared_function, is_in_body, is_name, names_of};
use super::macros::{TYPE_KEYWORDS, is_macro_name, is_name as could_be_name};
use super::objc;
use super::tokens::{Code, Token};
use crate::models::{
    BUILTIN_RECEIVER, CREATION_RECEIVER, EntityKind, GLOBAL_RECEIVER, ImportScope, MACRO_RECEIVER,
    ReferenceIntent, UNKNOWN_RECEIVER,
};
use crate::pipeline::parser::declared_types::{DeclaredTypes, POINTS_TO, StandsFor};
use crate::pipeline::parser::lines::Lines;
use crate::pipeline::parser::passed::{is_handed_over, passed};
use crate::pipeline::parser::utils::{is_capitalized, node_text};

/// What is called as a function is, and is none.
const CASTS: [&str; 4] = [
    "static_cast",
    "dynamic_cast",
    "reinterpret_cast",
    "const_cast",
];

/// The functions creating an object of the type their template argument names.
const MAKERS: [&str; 2] = ["make_unique", "make_shared"];

/// The nodes a type is written as where it is defined or named.
const SPECIFIERS: [&str; 4] = [
    "class_specifier",
    "struct_specifier",
    "union_specifier",
    "enum_specifier",
];

/// What is collected, and from where.
struct References<'a> {
    source: &'a [u8],
    types: &'a DeclaredTypes,
    /// Whether declaring a variable creates an object: not in C.
    creates: bool,
    /// Whether reading a member may call a method: in Objective-C.
    reads_members: bool,
    /// Whether the functions and the types in the code, which record their
    /// own references, are left out.
    skips_declarations: bool,
    /// The references found, each with the byte it is at.
    found: Vec<(ReferenceIntent, usize)>,
}

/// Those `function`, of a file of the language `lang_name`, makes.
pub(crate) fn extract_reference_intents_cpp(
    function: Node<'_>,
    source: &[u8],
    lang_name: &str,
    types: &DeclaredTypes,
    intents: &mut Vec<ReferenceIntent>,
) {
    let mut references = References::of(source, lang_name, types);
    references.visit(function);
    intents.extend(references.found.into_iter().map(|(intent, _)| intent));
}

/// Every reference of the file with the tree `root`, with its position.
pub(crate) fn collect_all_references_cpp(
    root: Node<'_>,
    source: &[u8],
    lang_name: &str,
    types: &DeclaredTypes,
    intents: &mut Vec<(ReferenceIntent, usize)>,
) {
    let mut references = References::of(source, lang_name, types);
    references.visit(root);
    intents.append(&mut references.found);
}

/// The types `class` extends and those of its fields. The calls it makes are
/// among those of the file.
pub(crate) fn extract_class_references_cpp(
    class: Node<'_>,
    source: &[u8],
    types: &DeclaredTypes,
    intents: &mut Vec<ReferenceIntent>,
) {
    let mut references = References {
        source,
        types,
        creates: false,
        reads_members: false,
        skips_declarations: true,
        found: Vec::new(),
    };
    if objc::container(class, source).is_some_and(|it| it.name != it.class) {
        let of_class = class.child_by_field_name("name");
        if let Some(name) = of_class {
            references.type_named(name, node_text(name, source));
        }
    }
    let mut cursor = class.walk();
    for part in class.named_children(&mut cursor) {
        match part.kind() {
            "base_class_clause" => references.bases(part, intents),
            "field_declaration_list" => references.visit(part),
            _ => {}
        }
    }
    let types = references.found.into_iter().map(|(intent, _)| intent);
    intents.extend(types.filter(|intent| matches!(intent, ReferenceIntent::TypeReference { .. })));
}

impl<'a> References<'a> {
    fn of(source: &'a [u8], lang_name: &str, types: &'a DeclaredTypes) -> Self {
        Self {
            source,
            types,
            creates: matches!(lang_name, "cpp" | "objcpp"),
            reads_members: objc::is_objc(lang_name),
            skips_declarations: false,
            found: Vec::new(),
        }
    }

    fn text(&self, node: Node<'_>) -> String {
        node_text(node, self.source)
    }

    fn push(&mut self, node: Node<'_>, intent: impl FnOnce(usize) -> ReferenceIntent) {
        let line = node.start_position().row + 1;
        self.found.push((intent(line), node.start_byte()));
    }

    fn call(
        &mut self,
        node: Node<'_>,
        method: String,
        receiver: Option<String>,
        arg_count: Option<usize>,
    ) {
        self.push(node, |line| ReferenceIntent::Call {
            method,
            receiver,
            line,
            arg_count,
        });
    }

    fn type_named(&mut self, node: Node<'_>, type_name: String) {
        self.push(node, |line| ReferenceIntent::TypeReference {
            type_name,
            line,
        });
    }

    fn visit(&mut self, node: Node<'_>) {
        if let Some((receiver, selector)) = objc::message(node, self.source) {
            return self.sent(node, receiver, selector);
        }
        match node.kind() {
            "call_expression" => return self.called(node),
            "field_expression" if self.reads_members => self.member_read(node),
            "new_expression" => {
                let arguments = node.child_by_field_name("arguments");
                self.created(node, node.child_by_field_name("type"), arguments);
            }
            "compound_literal_expression" if self.creates => {
                let values = node.child_by_field_name("value");
                self.created(node, node.child_by_field_name("type"), values);
            }
            "declaration" if self.creates => self.declared(node),
            "field_initializer" => return self.initialized(node),
            "type_identifier" => return self.type_or_macro(node),
            "qualified_identifier" => {
                self.function_passed(node);
                return self.path(node);
            }
            "identifier" => {
                if let Some(selector) = objc::selector_named(node, self.source) {
                    let own = Some("this".to_string());
                    return self.push(node, |line| passed(selector, own, line));
                }
                self.function_passed(node);
                return self.macro_used(node);
            }
            "base_class_clause" => return,
            _ => {}
        }
        if self.skips_declarations && is_declared_apart(node, self.source) {
            return;
        }
        let is_guard = is_include_guard(node, self.source);
        let mut cursor = node.walk();
        let mut has_child = cursor.goto_first_child();
        while has_child {
            let child = cursor.node();
            let is_of_guard = is_guard && matches!(cursor.field_name(), Some("name" | "condition"));
            let is_name = is_declared_name(node, child, cursor.field_name());
            if child.is_named() && !is_name && !is_of_guard {
                self.visit(child);
            }
            has_child = cursor.goto_next_sibling();
        }
    }

    /// `[receiver selector]`.
    fn sent(&mut self, message: Node<'_>, receiver: Node<'_>, selector: String) {
        let class = Some(receiver).filter(|receiver| receiver.kind() == "identifier");
        let class = class.map(|class| self.text(class));
        match class.filter(|class| is_capitalized(class)) {
            Some(class) => self.type_named(receiver, class),
            None => self.visit(receiver),
        }
        let arguments = message.child_by_field_name("arguments");
        if let Some(arguments) = arguments {
            self.visit(arguments);
        }
        let receiver = objc::cast_receiver(message, self.source).unwrap_or(receiver);
        let on = self.types.receiver(receiver, self.source);
        let on = on.strip_prefix(POINTS_TO).unwrap_or(&on).to_string();
        self.call(message, selector, Some(on), arguments.map(count_of));
    }

    /// `motor.speed`, which calls the method `speed` in Objective-C. What a
    /// value of an unknown type holds may be the field of a structure.
    fn member_read(&mut self, access: Node<'_>) {
        let field = |name| access.child_by_field_name(name);
        let (Some(object), Some(member)) = (field("argument"), field("field")) else {
            return;
        };
        let is_member = field("operator").is_some_and(|operator| operator.kind() == ".");
        let receiver = self.types.receiver(object, self.source);
        if !is_member
            || [UNKNOWN_RECEIVER, BUILTIN_RECEIVER]
                .iter()
                .any(|none| receiver.starts_with(none))
        {
            return;
        }
        let member = self.text(member);
        self.push(access, |line| ReferenceIntent::MemberAccess {
            member,
            receiver,
            line,
        });
    }

    /// The types the template arguments in the path `name` are.
    fn template_arguments(&mut self, name: Node<'_>) {
        let mut cursor = name.walk();
        for part in name.named_children(&mut cursor) {
            match part.kind() {
                "template_argument_list" => self.visit(part),
                _ => self.template_arguments(part),
            }
        }
    }

    /// A call, and what its callee and its arguments refer to.
    fn called(&mut self, call: Node<'_>) {
        let arguments = call.child_by_field_name("arguments");
        if let Some(callee) = call.child_by_field_name("function") {
            let arg_count = arguments.map(count_of);
            match callee.kind() {
                "identifier" | "field_identifier" | "template_function" => {
                    self.template_arguments(callee);
                    self.function_called(call, callee, arg_count);
                }
                "qualified_identifier" => {
                    self.path(callee);
                    self.function_called(call, callee, arg_count);
                }
                "field_expression" => {
                    if let Some(object) = callee.child_by_field_name("argument") {
                        self.visit(object);
                    }
                    self.method_called(call, callee, arg_count);
                }
                _ => self.visit(callee),
            }
        }
        if let Some(arguments) = arguments {
            self.visit(arguments);
        }
    }

    /// `open()`, `eng::open()`, `make<int>()`.
    fn function_called(&mut self, call: Node<'_>, callee: Node<'_>, arg_count: Option<usize>) {
        let (mut names, _) = names_of(callee, self.source);
        let Some(name) = names.pop() else {
            return;
        };
        if names.is_empty()
            && (CASTS.contains(&name.as_str())
                || self.types.is_local_value(&name, callee.start_byte()))
        {
            return;
        }
        if MAKERS.contains(&name.as_str()) {
            let mut made = callee;
            while let Some(inner) = made
                .child_by_field_name("name")
                .filter(|_| made.kind() == "qualified_identifier")
            {
                made = inner;
            }
            let made = made
                .child_by_field_name("arguments")
                .and_then(|arguments| arguments.named_child(0))
                .and_then(|argument| argument.child_by_field_name("type"));
            self.created(call, made, call.child_by_field_name("arguments"));
        }
        let scope = self.scope_of(&names, callee.start_byte());
        self.call(call, name, scope, arg_count);
    }

    /// `open`, `&eng::Motor::open`, handed over as they are.
    fn function_passed(&mut self, path: Node<'_>) {
        let (mut names, last) = names_of(path, self.source);
        let Some(name) = names.pop() else {
            return;
        };
        let at = path.start_byte();
        let is_variable = names.is_empty() && self.types.is_variable(&name, at);
        let is_type = last.kind() == "type_identifier";
        if is_variable || is_type || is_macro_name(&name) || !is_handed_over(path) {
            return;
        }
        let scope = self.scope_of(&names, at);
        self.push(path, |line| passed(name, scope, line));
    }

    /// `repo.open()`, `repo->Base::open()`.
    fn method_called(&mut self, call: Node<'_>, callee: Node<'_>, arg_count: Option<usize>) {
        let Some(field) = callee.child_by_field_name("field") else {
            return;
        };
        self.template_arguments(field);
        let (mut names, _) = names_of(field, self.source);
        let Some(name) = names.pop() else {
            return;
        };
        let scope = self.scope_of(&names, field.start_byte());
        let receiver = scope.unwrap_or_else(|| self.receiver(callee));
        self.call(call, name, Some(receiver), arg_count);
    }

    /// What a function named after the scopes `names` at byte `at` is called
    /// on: `eng::Motor::`, or `::` for one of the global scope. An alias is the
    /// type it stands for, and a type parameter may be any.
    fn scope_of(&self, names: &[String], at: usize) -> Option<String> {
        if names.is_empty() {
            return None;
        }
        let path = names.join("::");
        Some(
            match self.types.stands_for(&path, &(at..at + 1), |_, _| false) {
                StandsFor::Itself => path + GLOBAL_RECEIVER,
                StandsFor::Type(path) => path + GLOBAL_RECEIVER,
                StandsFor::Nothing => UNKNOWN_RECEIVER.to_string(),
            },
        )
    }

    /// The receiver of the member `access` reads. The type of a smart pointer
    /// is the one it holds, which `->` reaches.
    fn receiver(&self, access: Node<'_>) -> String {
        let Some(object) = access.child_by_field_name("argument") else {
            return UNKNOWN_RECEIVER.to_string();
        };
        let receiver = self.types.receiver(object, self.source);
        let Some(held) = receiver.strip_prefix(POINTS_TO) else {
            return receiver;
        };
        let is_reached = held.contains('.')
            || object.kind() == "parenthesized_expression"
            || access
                .child_by_field_name("operator")
                .is_some_and(|operator| operator.kind() == POINTS_TO);
        if is_reached { held } else { BUILTIN_RECEIVER }.to_string()
    }

    /// The creation of an object of the type `written`, from `arguments`.
    fn created(&mut self, at: Node<'_>, written: Option<Node<'_>>, arguments: Option<Node<'_>>) {
        let arg_count = arguments.map_or(0, count_of);
        self.created_with(at, written, arg_count);
    }

    fn created_with(&mut self, at: Node<'_>, written: Option<Node<'_>>, arg_count: usize) {
        let Some(written) = written.and_then(type_path) else {
            return;
        };
        let (mut names, _) = names_of(written, self.source);
        let Some(name) = names.pop() else {
            return;
        };
        self.call(at, name, Some(creation_of(&names)), Some(arg_count));
    }

    /// The objects a declaration creates: `Repo a, b(path), c{path}, d[2];`.
    fn declared(&mut self, declaration: Node<'_>) {
        let written = declaration.child_by_field_name("type").and_then(type_path);
        if written.is_none() || self.is_extern(declaration) {
            return;
        }
        let mut cursor = declaration.walk();
        for declarator in declaration.children_by_field_name("declarator", &mut cursor) {
            // Neither a pointer nor a reference.
            let is_value = declarator
                .child_by_field_name("declarator")
                .is_some_and(|name| name.kind() == "identifier");
            let arg_count = match declarator.kind() {
                "identifier" => Some(0),
                "array_declarator" if is_value => Some(0),
                "init_declarator" if is_value => declarator
                    .child_by_field_name("value")
                    .filter(|value| matches!(value.kind(), "argument_list" | "initializer_list"))
                    .map(count_of),
                // `Repo repo(path);` reads as a function taking a `path`.
                "function_declarator" if is_value && is_in_body(declaration) => {
                    let list = declarator.child_by_field_name("parameters");
                    let arg_count = list.and_then(arguments_read_as_parameters);
                    if let Some(list) = list.filter(|_| arg_count.is_some()) {
                        self.calls_read_as_parameters(list);
                    }
                    arg_count
                }
                _ => None,
            };
            if let Some(arg_count) = arg_count {
                self.created_with(declarator, written, arg_count);
            }
        }
    }

    /// The calls among the arguments `list` holds, read as parameters:
    /// `path(dir)` reads as one of a type `path`, itself a function.
    fn calls_read_as_parameters(&mut self, list: Node<'_>) {
        let mut cursor = list.walk();
        for parameter in list.named_children(&mut cursor) {
            let callee = parameter.child_by_field_name("type");
            let mut declarator = parameter.child_by_field_name("declarator");
            let mut arguments = None;
            // `find(name)(size)`: the innermost ones are those of `find`.
            while let Some(call) =
                declarator.filter(|call| call.kind() == "abstract_function_declarator")
            {
                arguments = call.child_by_field_name("parameters");
                if let Some(arguments) = arguments {
                    self.calls_read_as_parameters(arguments);
                }
                declarator = call.child_by_field_name("declarator");
            }
            if let (Some(callee), Some(arguments), None) = (callee, arguments, declarator) {
                self.function_called(parameter, callee, Some(count_of(arguments)));
            }
        }
    }

    fn is_extern(&self, declaration: Node<'_>) -> bool {
        let mut cursor = declaration.walk();
        declaration
            .children(&mut cursor)
            .any(|child| child.kind() == "storage_class_specifier" && self.text(child) == "extern")
    }

    /// `Base(path)` among what a constructor initializes. A field is told from
    /// a type by its name.
    fn initialized(&mut self, initializer: Node<'_>) {
        let mut cursor = initializer.walk();
        for part in initializer.named_children(&mut cursor) {
            if !is_name(part) {
                self.visit(part);
                continue;
            }
            self.template_arguments(part);
            let (mut names, _) = names_of(part, self.source);
            let Some(name) = names.pop().filter(|name| is_capitalized(name)) else {
                continue;
            };
            let receiver = creation_of(&names);
            let last = u32::try_from(initializer.named_child_count().saturating_sub(1));
            let arguments = last.ok().and_then(|last| initializer.named_child(last));
            self.call(initializer, name, Some(receiver), arguments.map(count_of));
        }
    }

    /// `Repo`, or the macro in `API int open();`.
    fn type_or_macro(&mut self, name: Node<'_>) {
        let text = self.text(name);
        if is_defined_macro(&text) {
            self.call(name, text.clone(), Some(MACRO_RECEIVER.to_string()), None);
        }
        self.type_named(name, text);
    }

    /// `eng::Repo`, a type, or `Mode::On`, a value of one.
    fn path(&mut self, path: Node<'_>) {
        self.template_arguments(path);
        let (mut names, last) = names_of(path, self.source);
        if last.kind() != "type_identifier" {
            names.pop();
            if names.last().is_none_or(|scope| !is_capitalized(scope)) {
                return;
            }
        }
        self.type_named(path, names.join("::"));
    }

    /// `LIMIT`, unless it is a variable.
    fn macro_used(&mut self, name: Node<'_>) {
        let text = self.text(name);
        if is_defined_macro(&text) && !self.types.is_local_value(&text, name.start_byte()) {
            self.call(name, text, Some(MACRO_RECEIVER.to_string()), None);
        }
    }

    /// The types a class extends: `public Base<T>, virtual eng::Other`.
    fn bases(&mut self, clause: Node<'_>, intents: &mut Vec<ReferenceIntent>) {
        // `@interface Motor : Base <Startable>`: all but what follows the `:`.
        let container = clause
            .parent()
            .and_then(|class| Some((class, objc::container(class, self.source)?)));
        let is_implemented = |base: Node<'_>| {
            container.as_ref().is_some_and(|(class, container)| {
                let header = &self.source[class.start_byte()..base.start_byte()];
                let last = header
                    .iter()
                    .rposition(|byte| matches!(byte, b':' | b'<' | b','));
                let is_base = last.is_some_and(|last| header[last] == b':');
                container.kind != EntityKind::ObjcProtocol && !is_base
            })
        };
        let mut cursor = clause.walk();
        for base in clause
            .named_children(&mut cursor)
            .filter(|base| is_type_path(*base))
        {
            self.template_arguments(base);
            let named = names_of(base, self.source).0.join("::");
            let line = base.start_position().row + 1;
            intents.push(if is_implemented(base) {
                ReferenceIntent::Implements {
                    interface: named,
                    line,
                }
            } else {
                ReferenceIntent::Extends {
                    parent: named,
                    line,
                }
            });
        }
    }
}

/// Whether `name` is written as that of a macro code defines: `__FILE__` and
/// `__AVX2__` are of the compiler.
fn is_defined_macro(name: &str) -> bool {
    is_macro_name(name) && !(name.starts_with("__") && name.ends_with("__"))
}

/// What the macro `definition` defines refers to, which its uses do: the
/// grammars do not read its value. Its parameters are names of nothing.
pub(crate) fn extract_macro_references_cpp(
    definition: Node<'_>,
    source: &[u8],
    intents: &mut Vec<ReferenceIntent>,
) {
    let Some(value) = definition.child_by_field_name("value") else {
        return;
    };
    let mut parameters = Vec::new();
    if let Some(list) = definition.child_by_field_name("parameters") {
        let mut cursor = list.walk();
        let names = list.named_children(&mut cursor);
        parameters.extend(names.map(|name| node_text(name, source)));
    }
    let is_parameter = |path: &str| {
        let first = path.split("::").next().unwrap_or(path);
        parameters.iter().any(|parameter| parameter == first)
    };
    let line = value.start_position().row + 1;
    let found = references_in(&node_text(value, source), value.start_byte(), line);
    intents.extend(
        found
            .into_iter()
            .map(|(intent, _)| intent)
            .filter(|intent| {
                let named = match intent {
                    ReferenceIntent::Call {
                        method, receiver, ..
                    } => receiver
                        .as_deref()
                        .filter(|receiver| {
                            receiver.len() > 2 && receiver.ends_with(GLOBAL_RECEIVER)
                        })
                        .unwrap_or(method),
                    ReferenceIntent::TypeReference { type_name, .. } => type_name,
                    _ => return true,
                };
                !is_parameter(named)
            }),
    );
}

/// The references in `written`, code the grammar is not given, which starts at
/// byte `at` of `line`, each with the byte it is at: the macros and the types
/// named, as far as their form tells, and the functions called.
pub(super) fn references_in(
    written: &str,
    at: usize,
    line: usize,
) -> Vec<(ReferenceIntent, usize)> {
    let code = Code::of(written);
    let lines = Lines::of(written.as_bytes());
    let mut found = Vec::new();
    let mut push = |word: usize, intent: &dyn Fn(usize) -> ReferenceIntent| {
        let start = code.bytes(word).start;
        found.push((intent(line + lines.line_of(start) - 1), at + start));
    };
    for word in 0..code.tokens.len() {
        let before = |count: usize| {
            word.checked_sub(count)
                .map_or("", |before| code.text(before))
        };
        if !could_be_name(&code, word) || before(1) == "::" {
            continue;
        }
        let (mut names, end) = path_from(&code, word);
        let is_member = before(1) == "." || before(1) == ">" && before(2) == "-";
        let is_macro = names.len() == 1 && is_defined_macro(&names[0]);
        let is_called = code.is_symbol(end, b'(');
        if is_macro {
            push(word, &|line| {
                call_of(&names[0], Some(MACRO_RECEIVER), line, None)
            });
        } else if is_called && let Some(name) = names.pop() {
            let scope = names.join("::") + GLOBAL_RECEIVER;
            let receiver = match (names.is_empty(), is_member) {
                (false, _) => Some(scope.as_str()),
                (true, true) => Some(UNKNOWN_RECEIVER),
                (true, false) => None,
            };
            let arguments = arguments(&code, end + 1..code.after_group(end).saturating_sub(1));
            let count = if arguments.len() == 1 && arguments[0].is_empty() {
                0
            } else {
                arguments.len()
            };
            push(word, &|line| call_of(&name, receiver, line, Some(count)));
        }
        // `(point *)`
        let is_pointed = code.is_symbol(end, b'*')
            && matches!(
                code.token(end + 1),
                None | Some(Token::Symbol(b')' | b',' | b'*' | b'>'))
            );
        let is_type = TYPE_KEYWORDS.contains(&before(1))
            || is_pointed
            || names.last().is_some_and(|name| is_capitalized(name));
        // A macro on its own, `API`, is no type.
        if is_type && !is_called && !is_member && code.tokens.len() > 1 {
            let type_name = names.join("::");
            push(word, &|line| ReferenceIntent::TypeReference {
                type_name: type_name.clone(),
                line,
            });
        }
    }
    found
}

fn call_of(
    method: &str,
    receiver: Option<&str>,
    line: usize,
    arg_count: Option<usize>,
) -> ReferenceIntent {
    ReferenceIntent::Call {
        method: method.to_string(),
        receiver: receiver.map(str::to_string),
        line,
        arg_count,
    }
}

/// The names of the path starting at token `word`, without their template
/// arguments, and the token after it.
fn path_from(code: &Code<'_>, word: usize) -> (Vec<String>, usize) {
    let mut names = vec![code.text(word).to_string()];
    let mut end = word + 1;
    loop {
        if code.is_symbol(end, b'<')
            && let Some(after) = code.after_template(end)
        {
            end = after;
        } else if code.token(end) == Some(Token::Scope) && code.token(end + 1) == Some(Token::Word)
        {
            names.push(code.text(end + 1).to_string());
            end += 2;
        } else {
            return (names, end);
        }
    }
}

/// What an object of a type named after the scopes `names` is created on:
/// `new eng`.
fn creation_of(names: &[String]) -> String {
    if names.is_empty() {
        CREATION_RECEIVER.to_string()
    } else {
        format!("{CREATION_RECEIVER} {}", names.join("::"))
    }
}

/// The path naming the type `node` writes: `Repo` for `struct Repo`, and
/// `None` for `int` and `auto`.
fn type_path(node: Node<'_>) -> Option<Node<'_>> {
    let is_named = SPECIFIERS.contains(&node.kind()) && node.child_by_field_name("body").is_none();
    let node = if is_named {
        node.child_by_field_name("name")?
    } else {
        node
    };
    is_type_path(node).then_some(node)
}

/// Whether `node` names a type by its path: not `int`, nor `auto`.
fn is_type_path(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "type_identifier" | "qualified_identifier" | "template_type"
    )
}

/// How many arguments `list` holds. The comments in it are nodes too (issue
/// #38).
fn count_of(list: Node<'_>) -> usize {
    let mut cursor = list.walk();
    let arguments = list.named_children(&mut cursor);
    arguments.filter(|child| child.kind() != "comment").count()
}

/// How many arguments a list read as the parameters of a function holds:
/// `none` when it is one of parameters, `(int size)`, or an empty one, which
/// declares a function.
fn arguments_read_as_parameters(list: Node<'_>) -> Option<usize> {
    let mut cursor = list.walk();
    let mut count = 0;
    for parameter in list.named_children(&mut cursor) {
        if parameter.kind() == "comment" {
            continue;
        }
        let written = parameter.child_by_field_name("type")?;
        if !is_type_path(written) || parameter.kind() != "parameter_declaration" {
            return None;
        }
        count += 1;
    }
    (count > 0).then_some(count)
}

/// Whether `child`, the field `field` of `parent`, is the name `parent`
/// declares.
fn is_declared_name(parent: Node<'_>, child: Node<'_>, field: Option<&str>) -> bool {
    match (parent.kind(), field) {
        (kind, Some("name")) if SPECIFIERS.contains(&kind) => {
            parent.child_by_field_name("body").is_some()
        }
        (
            "alias_declaration"
            | "namespace_definition"
            | "namespace_alias_definition"
            | "concept_definition"
            | "enumerator"
            | "optional_type_parameter_declaration"
            | "preproc_def"
            | "preproc_function_def",
            Some("name"),
        )
        | ("preproc_params", _) => true,
        (_, Some("declarator"))
        | (
            "type_parameter_declaration"
            | "variadic_type_parameter_declaration"
            | "reference_declarator"
            | "parenthesized_declarator"
            | "attributed_declarator"
            | "variadic_declarator"
            | "structured_binding_declarator",
            None,
        ) => is_name(child) && child.kind() != "operator_cast",
        _ => false,
    }
}

/// Whether `node` keeps its file from being read twice: `#ifndef REPO_H`, or
/// `#if !defined(REPO_H)`, followed by `#define REPO_H`. It uses no macro.
fn is_include_guard(node: Node<'_>, source: &[u8]) -> bool {
    let tested = match node.kind() {
        "preproc_ifdef" => node.child_by_field_name("name"),
        "preproc_if" => node.child_by_field_name("condition"),
        _ => None,
    };
    let Some(tested) = tested else {
        return false;
    };
    let mut cursor = node.walk();
    let mut body = node.named_children(&mut cursor);
    let first = body.find(|child| child.id() != tested.id() && child.kind() != "comment");
    let Some(defined) = first.filter(|first| first.kind() == "preproc_def") else {
        return false;
    };
    let has_value = defined.child_by_field_name("value").is_some();
    let Some(name) = defined.child_by_field_name("name").filter(|_| !has_value) else {
        return false;
    };
    let name = node_text(name, source);
    match node.child(0).map(|directive| directive.kind()) {
        Some("#ifndef") => node_text(tested, source) == name,
        Some("#if") => {
            let tested = node_text(tested, source);
            let tested = tested.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')'));
            let words: String = tested.collect();
            words == format!("!defined{name}")
        }
        _ => false,
    }
}

/// Whether `node`, a member of a class, is a function or a type, which records
/// the references it makes.
fn is_declared_apart(node: Node<'_>, source: &[u8]) -> bool {
    match node.kind() {
        "function_definition" => true,
        "declaration" | "field_declaration" => {
            let mut cursor = node.walk();
            node.children_by_field_name("declarator", &mut cursor)
                .any(|declarator| declares_function(declarator, source))
        }
        kind if SPECIFIERS.contains(&kind) => {
            let has = |field| node.child_by_field_name(field).is_some();
            has("body") && has("name")
        }
        _ => false,
    }
}

/// Whether `declarator` is that of a function, through those of the type it
/// returns.
fn declares_function(declarator: Node<'_>, source: &[u8]) -> bool {
    if matches!(declarator.kind(), "function_declarator" | "operator_cast")
        && declared_function(declarator, source).is_some()
    {
        return true;
    }
    if !declarator.kind().ends_with("_declarator") {
        return false;
    }
    let mut cursor = declarator.walk();
    declarator
        .named_children(&mut cursor)
        .any(|inner| declares_function(inner, source))
}

/// What the names of a file stand for: `using eng::Motor;`,
/// `using namespace eng;`, `namespace fs = std::filesystem;`.
pub(crate) fn extract_import_scope_cpp(root: Node<'_>, source: &[u8]) -> ImportScope {
    let mut scope = ImportScope::default();
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        match node.kind() {
            "using_declaration" => {
                let is_namespace = node
                    .children(&mut node.walk())
                    .any(|child| child.kind() == "namespace");
                if let Some(named) = node.named_child(0) {
                    let (names, _) = names_of(named, source);
                    let path = names.join("::").trim_start_matches(':').to_string();
                    match names.last() {
                        _ if is_namespace => scope.wildcards.push(path),
                        Some(name) if names.len() > 1 => {
                            scope.imports.push((name.clone(), path));
                        }
                        _ => {}
                    }
                }
            }
            "namespace_alias_definition" => {
                let last = u32::try_from(node.named_child_count().saturating_sub(1));
                let name = node.child_by_field_name("name");
                let named = last.ok().and_then(|last| node.named_child(last));
                if let (Some(name), Some(named)) = (name, named) {
                    let path = names_of(named, source).0.join("::");
                    scope.imports.push((node_text(name, source), path));
                }
            }
            // Those of a function are read as those of the file.
            _ if cursor.goto_first_child() => continue,
            _ => {}
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return scope;
            }
        }
    }
}
