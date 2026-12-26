//! What the objects of a module, and the prototypes of its functions, are made
//! of besides the functions written in them: `base` for
//! `const valve = { ...base }`, `Pump` for
//! `Valve.prototype = Object.create(Pump.prototype)`. A call of a method none
//! of these has is one of nothing the file declares (issue #246).

use tree_sitter::Node;

use super::modules::{ModuleName, WHOLE_MODULE};
use super::objects::{object_of, objects_of};
use crate::pipeline::parser::utils::node_text;

/// What follows the name of an object, or of a function whose prototype is
/// told of, among the names a file gives
/// ([`crate::models::ParsedEntity::given_names`]).
pub(crate) const PARTS: &str = ".*";

/// A part that is no name: anything may be in it.
pub(crate) const ANY_PART: &str = "?";

/// The functions giving the first of their arguments the methods of the
/// others, by the last name of their path.
const INHERITING: [&str; 5] = ["inherits", "_inherits", "__extends", "inherit", "extends"];

/// `valve.*=` for each object the file names, by the name of a constant or of
/// a field of a class (`Page.store`), then `valve.*=base` for each of its
/// parts: a name of the file, `make()`, `./base#base` for an imported one, or
/// [`ANY_PART`]. The same for the functions whose prototype is made of others.
pub(crate) fn parts(root: Node<'_>, source: &[u8], imported: &[ModuleName]) -> Vec<String> {
    let reader = Reader { source, imported };
    let mut parts = Vec::new();
    let objects = objects_of(root, source);
    // What a function returns has no name.
    for (owner, object) in objects.iter().filter(|(owner, _)| !owner.ends_with(')')) {
        parts.push(format!("{owner}{PARTS}="));
        reader.spread(owner, *object, &mut parts);
    }
    let tells_prototypes = ["prototype", "nherit", "__extends"];
    let text = String::from_utf8_lossy(source);
    if tells_prototypes.iter().any(|word| text.contains(word)) {
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            reader.prototype(node, &mut parts);
            let mut cursor = node.walk();
            pending.extend(node.named_children(&mut cursor));
        }
    }
    parts.sort();
    parts.dedup();
    parts
}

struct Reader<'s> {
    source: &'s [u8],
    imported: &'s [ModuleName],
}

impl Reader<'_> {
    fn text(&self, node: Node<'_>) -> String {
        node_text(node, self.source)
    }

    /// The parts `object` spreads into `owner`: `{ ...base, ...make() }`.
    fn spread(&self, owner: &str, object: Node<'_>, parts: &mut Vec<String>) {
        let mut cursor = object.walk();
        let spread = object.named_children(&mut cursor);
        for part in spread.filter(|member| member.kind() == "spread_element") {
            let part = part.named_child(0).map(|value| self.part(value));
            parts.extend(part.map(|part| format!("{owner}{PARTS}={part}")));
        }
    }

    /// What `value` is among the parts of an object.
    fn part(&self, value: Node<'_>) -> String {
        let (name, call) = match value.kind() {
            "identifier" => (Some(value), ""),
            "call_expression" => (value.child_by_field_name("function"), "()"),
            _ => (None, ""),
        };
        let Some(name) = name.filter(|name| name.kind() == "identifier") else {
            return ANY_PART.to_string();
        };
        let name = self.text(name);
        let taken = self.imported.iter().find(|taken| taken.local == name);
        match taken.map(|taken| (taken, taken.original.as_deref())) {
            None => format!("{name}{call}"),
            Some((taken, Some(original))) if original != WHOLE_MODULE => {
                format!("{}#{original}{call}", taken.module)
            }
            Some(_) => ANY_PART.to_string(),
        }
    }

    /// What `node` says of the prototype of a function.
    fn prototype(&self, node: Node<'_>, parts: &mut Vec<String>) {
        let field = |name| node.child_by_field_name(name);
        match node.kind() {
            "assignment_expression" => {
                let (Some(left), Some(right)) = (field("left"), field("right")) else {
                    return;
                };
                // `Valve.prototype.run = Pump.prototype.run`
                let copied = left
                    .child_by_field_name("object")
                    .filter(|_| right.kind() == "member_expression");
                let owner = self.of_prototype(left);
                let whole = owner.or_else(|| {
                    let property = left.child_by_field_name("property")?;
                    let object = left.child_by_field_name("object")?;
                    let is_link = self.text(property) == "__proto__";
                    is_link.then(|| self.of_prototype(object)).flatten()
                });
                if let Some(owner) = whole {
                    self.give(&owner, right, parts);
                } else if let Some(owner) = copied.and_then(|object| self.of_prototype(object)) {
                    parts.push(format!("{owner}{PARTS}={ANY_PART}"));
                }
            }
            "call_expression" => self.inheriting_call(node, parts),
            _ => {}
        }
    }

    /// `Pump` for `Pump.prototype`.
    fn of_prototype(&self, node: Node<'_>) -> Option<String> {
        let object = node.child_by_field_name("object")?;
        let property = node.child_by_field_name("property")?;
        let is_prototype = node.kind() == "member_expression"
            && object.kind() == "identifier"
            && self.text(property) == "prototype";
        is_prototype.then(|| self.text(object))
    }

    /// Records that the prototype of `owner` has what `value` has.
    fn give(&self, owner: &str, value: Node<'_>, parts: &mut Vec<String>) {
        if let Some(object) = object_of(value, self.source) {
            self.spread(owner, object, parts);
            return;
        }
        let part = match value.kind() {
            // `jQuery.fn = jQuery.prototype = { … }`
            "assignment_expression" => {
                if let Some(right) = value.child_by_field_name("right") {
                    self.give(owner, right, parts);
                }
                return;
            }
            "new_expression" => value
                .child_by_field_name("constructor")
                .map(|made| self.part(made)),
            "call_expression" => {
                let arguments = value.child_by_field_name("arguments");
                let first = arguments.and_then(|arguments| arguments.named_child(0));
                let function = value.child_by_field_name("function");
                let is_create = function.is_some_and(|it| self.text(it) == "Object.create");
                first.filter(|_| is_create).map(|made| self.source_of(made))
            }
            _ => Some(self.source_of(value)),
        };
        let part = part.unwrap_or_else(|| ANY_PART.to_string());
        if part != owner {
            parts.push(format!("{owner}{PARTS}={part}"));
        }
    }

    /// What the methods of `value`, a prototype or an object, are those of.
    fn source_of(&self, value: Node<'_>) -> String {
        let prototype = self.of_prototype(value).is_some();
        let function = value.child_by_field_name("object").filter(|_| prototype);
        self.part(function.unwrap_or(value))
    }

    /// `util.inherits(Valve, Pump)`, `Object.assign(Valve.prototype, base)`.
    fn inheriting_call(&self, call: Node<'_>, parts: &mut Vec<String>) {
        let field = |name| call.child_by_field_name(name);
        let (Some(function), Some(arguments)) = (field("function"), field("arguments")) else {
            return;
        };
        let mut cursor = arguments.walk();
        let mut given = arguments.named_children(&mut cursor);
        let Some(first) = given.next() else {
            return;
        };
        let function = self.text(function);
        let name = function.rsplit('.').next().unwrap_or(&function);
        let owner = self.of_prototype(first).or_else(|| {
            let is_inheriting = first.kind() == "identifier" && INHERITING.contains(&name);
            is_inheriting.then(|| self.text(first))
        });
        if let Some(owner) = owner {
            for value in given {
                self.give(&owner, value, parts);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::modules::ModuleNames;
    use super::*;
    use crate::pipeline::parser::test_utils::{parse_javascript_snippet, parse_typescript_snippet};

    #[test]
    fn the_parts_of_objects_and_prototypes_are_told() {
        for (code, expected) in [
            ("const a = { b() {} };", &["a.*="][..]),
            (
                "import lib, { base as it, make } from './lib';\nimport * as all from './all';\n\
                 export const a = Object.freeze({ ...lib, ...it, ...make(), ...own, ...all, ...x.y });",
                &[
                    "a.*=",
                    "a.*=./lib#base",
                    "a.*=./lib#default",
                    "a.*=./lib#make()",
                    "a.*=?",
                    "a.*=own",
                ],
            ),
            ("const a = make({ ...b });", &[]),
            ("function a() { return { ...b }; }", &[]),
            (
                "export class A { b = { ...c }; d = 1; }",
                &["A.b.*=", "A.b.*=c"],
            ),
            ("A.prototype = Object.create(B.prototype, {});", &["A.*=B"]),
            ("A.prototype = new B(1);", &["A.*=B"]),
            ("A.prototype.__proto__ = B.prototype;", &["A.*=B"]),
            ("A.fn = A.prototype = { b() {}, ...c };", &["A.*=c"]),
            ("A.prototype = make();", &["A.*=?"]),
            ("A.prototype.b = B.prototype.b;", &["A.*=?"]),
            ("A.prototype.b = function () {};", &[]),
            ("require('util').inherits(A, B);", &["A.*=B"]),
            (
                "Object.assign(A.prototype, B.prototype, c, { d() {} });",
                &["A.*=B", "A.*=c"],
            ),
            (
                "(function (Base) { __extends(A, Base); })(B);",
                &["A.*=Base"],
            ),
            ("Object.assign(a, b); a.prototypes = c;", &[]),
        ] {
            for tree in [
                parse_javascript_snippet(code),
                parse_typescript_snippet(code),
            ] {
                let tree = tree.expect("the tree");
                let source = code.as_bytes();
                let names = ModuleNames::of(tree.root_node(), source, "a.js");
                let told = parts(tree.root_node(), source, &names.imported);
                assert_eq!(told, expected, "{code}");
            }
        }
    }
}
