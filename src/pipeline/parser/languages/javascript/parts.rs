//! What the objects of a module, and the prototypes of its functions, are made
//! of besides the functions written in them: `base` for
//! `const valve = { ...base }`, `Pump` for
//! `Valve.prototype = Object.create(Pump.prototype)`. A call of a method none
//! of these has is one of nothing the file declares (issues #246, #253).

use std::cmp::Reverse;
use std::collections::HashSet;

use tree_sitter::{Node, Point};

use super::bindings::member_name;
use super::modules::{DEFAULT_EXPORT, ModuleName, WHOLE_MODULE, required};
use super::objects::{has_functions, is_function_of_object, object_of, objects_of};
use crate::pipeline::parser::declared_types::DeclaredTypes;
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

/// Those that may as well merge two objects, unless the first is a function.
const MERGING: [&str; 3] = ["extend", "_extend", "_extends"];

/// The objects names of the file, or of another script, are read from too:
/// `exports.Pump`, `window.Pump`.
const HOLDERS: [&str; 6] = [
    "exports",
    "module",
    "window",
    "self",
    "global",
    "globalThis",
];

/// How many variables are followed to what a value is read from.
const MAX_VARIABLES: usize = 4;

/// What `part` says is written for a prototype, with its first and its last
/// line: the function `run` of `run{4-6}`, or the object it is one of, which
/// has no name (`{3-9}`).
pub(crate) fn written(part: &str) -> Option<(&str, (usize, usize))> {
    let (name, lines) = part.strip_suffix('}')?.rsplit_once('{')?;
    let (first, last) = lines.split_once('-')?;
    Some((name, (first.parse().ok()?, last.parse().ok()?)))
}

/// `Phaser.Sprite` for the part `<Phaser.Sprite>`, a name the file does not
/// declare.
pub(crate) fn undeclared(part: &str) -> Option<&str> {
    part.strip_prefix('<')?.strip_suffix('>')
}

/// `valve.*=` for each object the file names, by the name of a constant or of
/// a field of a class (`Page.store`), then `valve.*=base` for each of its
/// parts: a name of the file, `make()`, `./base#base` for an imported one,
/// `<Tank>` for one a script loaded beside the file may declare, or
/// [`ANY_PART`]. The same for the functions whose prototype is made of others,
/// with the lines of the objects written for it (`Valve.*={3-9}`) and of each
/// function of these (`Valve.*=run{4-6}`), since an object in one may have some
/// too. The methods of each part hide those of the next ones ([`Had`]).
pub(crate) fn parts(
    root: Node<'_>,
    source: &[u8],
    imported: &[ModuleName],
    types: &DeclaredTypes,
) -> Vec<String> {
    let mut reader = Reader {
        source,
        imported,
        types,
        written: HashSet::new(),
    };
    let mut parts = Told::default();
    let objects = objects_of(root, source);
    // What a function returns has no name.
    for (owner, object) in objects.iter().filter(|(owner, _)| !owner.ends_with(')')) {
        parts.add(owner, Had::Written, *object, "");
        reader.spread(owner, *object, &mut parts);
    }
    let tells_prototypes = ["prototype", "nherit", "xtend(", "xtends("];
    let text = String::from_utf8_lossy(source);
    if tells_prototypes.iter().any(|word| text.contains(word)) {
        let mut telling = Vec::new();
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            if matches!(node.kind(), "assignment_expression" | "call_expression") {
                telling.push(node);
            }
            let mut cursor = node.walk();
            pending.extend(node.named_children(&mut cursor));
        }
        let assigned = telling
            .iter()
            .filter_map(|node| node.child_by_field_name("left"));
        let written = assigned.filter_map(|left| {
            let member = || reader.of_prototype(left.child_by_field_name("object")?);
            reader.of_prototype(left).or_else(member)
        });
        reader.written = written.collect();
        for node in telling {
            reader.prototype(node, &mut parts);
        }
    }
    parts.in_order()
}

/// How an object, or the prototype of a function, has the methods of a part.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Had {
    /// They are written in it.
    Written,
    /// It is given them, those given last hiding the others:
    /// `Object.assign(Valve.prototype, base)`, `{ ...base }`.
    Given,
    /// It is made from what has them: `Object.create(Pump.prototype)`.
    Inherited,
}

/// The parts told so far, with where each is written.
#[derive(Default)]
struct Told(Vec<(Had, Reverse<usize>, String)>);

impl Told {
    /// Records that `owner` has `part`, which `node` writes.
    fn add(&mut self, owner: &str, had: Had, node: Node<'_>, part: &str) {
        let told = format!("{owner}{PARTS}={part}");
        self.0.push((had, Reverse(node.start_byte()), told));
    }

    fn in_order(mut self) -> Vec<String> {
        self.0.sort();
        let mut seen = HashSet::new();
        let told = self.0.into_iter().map(|(_, _, told)| told);
        told.filter(|told| seen.insert(told.clone())).collect()
    }
}

struct Reader<'s> {
    source: &'s [u8],
    imported: &'s [ModuleName],
    types: &'s DeclaredTypes,
    /// The functions whose prototype the file writes, by name.
    written: HashSet<String>,
}

impl Reader<'_> {
    fn text(&self, node: Node<'_>) -> String {
        node_text(node, self.source)
    }

    /// The parts `object` spreads into `owner`: `{ ...base, ...make() }`.
    fn spread(&self, owner: &str, object: Node<'_>, parts: &mut Told) {
        let mut cursor = object.walk();
        let spread = object.named_children(&mut cursor);
        for member in spread.filter(|member| member.kind() == "spread_element") {
            let value = member.named_child(0);
            if let Some(part) = value.and_then(|value| self.part(value, WHOLE_MODULE)) {
                parts.add(owner, Had::Given, member, &part);
            }
        }
    }

    /// What `value` is among the parts of an object, `whole` being the export
    /// a module imported whole is there. `None` for what has no method a file
    /// declares: a string, something of the platform.
    fn part(&self, value: Node<'_>, whole: &str) -> Option<String> {
        if let Some(function) = self.with_prototype(value) {
            return self.part(function, DEFAULT_EXPORT);
        }
        if let Some((module, property)) = required(value, self.source) {
            let original = property.as_deref().unwrap_or(whole);
            return Some(format!("{module}#{original}"));
        }
        match value.kind() {
            "null" | "undefined" | "string" | "number" | "true" | "false" => None,
            "identifier" | "member_expression" => self.named(value, whole),
            "call_expression" => Some(self.returned_by(value)),
            _ => Some(ANY_PART.to_string()),
        }
    }

    /// `make()`, for a call of a function by its name.
    fn returned_by(&self, call: Node<'_>) -> String {
        let function = call.child_by_field_name("function");
        let function = function.filter(|function| function.kind() == "identifier");
        let Some(name) = function.map(|function| self.text(function)) else {
            return ANY_PART.to_string();
        };
        let taken = self.taken(&name);
        match taken.map(|taken| (taken, taken.original.as_deref())) {
            None => name + "()",
            Some((taken, Some(original))) if original != WHOLE_MODULE => {
                format!("{}#{original}()", taken.module)
            }
            Some(_) => ANY_PART.to_string(),
        }
    }

    /// [`Self::part`], for a name or what is read from one
    /// (`events.EventEmitter`).
    fn named(&self, value: Node<'_>, whole: &str) -> Option<String> {
        let any = || Some(ANY_PART.to_string());
        let Some(path) = self.path(value) else {
            return any();
        };
        let path = self.followed(path, value.start_byte());
        // `const proto = Pump.prototype`
        let (path, whole) = match path.strip_suffix(".prototype") {
            Some(function) => (function, DEFAULT_EXPORT),
            None => (path.as_str(), whole),
        };
        let (name, read) = root_of(path);
        if let Some(taken) = self.taken(name) {
            let original = match (taken.original.as_deref(), read) {
                (Some(WHOLE_MODULE), read) => read.unwrap_or(whole).to_string(),
                (Some(original), Some(read)) => format!("{original}.{read}"),
                (original, _) => original.unwrap_or(ANY_PART).to_string(),
            };
            return Some(format!("{}#{original}", taken.module));
        }
        // `window.Pump = function () {}` declares no `Pump`.
        if self.types.declares(name) || self.written.contains(name) {
            return if read.is_none() {
                Some(path.to_string())
            } else {
                any()
            };
        }
        if HOLDERS.contains(&name) {
            return any();
        }
        // A module sees no name of another script.
        let is_script = self.imported.is_empty();
        is_script.then(|| format!("<{path}>"))
    }

    /// `path`, read at byte `at`, through the variables it starts with:
    /// `events.EventEmitter` for `Base`, with `const Base =
    /// events.EventEmitter`.
    fn followed(&self, path: String, at: usize) -> String {
        let (mut path, mut at) = (path, at);
        for _ in 0..MAX_VARIABLES {
            let (name, read) = root_of(&path);
            if self.taken(name).is_some() {
                break;
            }
            let Some((mut names, read_at)) = self.types.read_through(name, at) else {
                break;
            };
            names.extend(read);
            (path, at) = (names.join("."), read_at);
        }
        path
    }

    /// What the file imports as `name`.
    fn taken(&self, name: &str) -> Option<&ModuleName> {
        self.imported.iter().find(|taken| taken.local == name)
    }

    /// The text of `value`, when it is made of names: `events.EventEmitter`.
    fn path(&self, value: Node<'_>) -> Option<String> {
        if value.kind() == "identifier" {
            return Some(self.text(value));
        }
        let is_member = value.kind() == "member_expression";
        let object = value.child_by_field_name("object").filter(|_| is_member)?;
        let property = value.child_by_field_name("property")?;
        Some(format!("{}.{}", self.path(object)?, self.text(property)))
    }

    /// What `node` says of the prototype of a function.
    fn prototype(&self, node: Node<'_>, parts: &mut Told) {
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
                    self.give(&owner, right, (WHOLE_MODULE, Had::Inherited), parts);
                } else if let Some(owner) = copied.and_then(|object| self.of_prototype(object)) {
                    parts.add(&owner, Had::Given, right, ANY_PART);
                }
            }
            "call_expression" => self.inheriting_call(node, parts),
            _ => {}
        }
    }

    /// The function `node` is the prototype of: `Pump` for `Pump.prototype`.
    fn with_prototype<'t>(&self, node: Node<'t>) -> Option<Node<'t>> {
        let function = node.child_by_field_name("object")?;
        let property = node.child_by_field_name("property")?;
        let is_prototype = node.kind() == "member_expression" && self.text(property) == "prototype";
        is_prototype.then_some(function)
    }

    /// The name of that function, if it has one.
    fn of_prototype(&self, node: Node<'_>) -> Option<String> {
        let function = self.with_prototype(node)?;
        (function.kind() == "identifier").then(|| self.text(function))
    }

    /// Records that the prototype of `owner` has what `value` has, `whole`
    /// being the export a module imported whole is there.
    fn give(&self, owner: &str, value: Node<'_>, (whole, had): (&str, Had), parts: &mut Told) {
        if let Some(object) = object_of(value, self.source) {
            if has_functions(object) {
                parts.add(owner, Had::Written, object, &lines_of(object));
            }
            let mut cursor = object.walk();
            let members = object.named_children(&mut cursor);
            for member in members.filter(|member| is_function_of_object(*member)) {
                let field = |name| member.child_by_field_name(name);
                let key = field("name").or_else(|| field("key"));
                if let Some(name) = key.and_then(member_name) {
                    let function = self.text(name) + &lines_of(member);
                    parts.add(owner, Had::Written, member, &function);
                }
            }
            self.spread(owner, object, parts);
            return;
        }
        let field = |name| value.child_by_field_name(name);
        let part = match value.kind() {
            // `jQuery.fn = jQuery.prototype = { … }`
            "assignment_expression" => {
                if let Some(right) = field("right") {
                    self.give(owner, right, (whole, had), parts);
                }
                return;
            }
            "new_expression" => {
                field("constructor").and_then(|made| self.part(made, DEFAULT_EXPORT))
            }
            "call_expression" if required(value, self.source).is_none() => {
                return self.give_result(owner, value, parts);
            }
            _ => self.part(value, whole),
        };
        if let Some(part) = part.filter(|part| part != owner) {
            parts.add(owner, had, value, &part);
        }
    }

    /// [`Self::give`] what the object `call` returns is made of:
    /// `Object.create(Pump.prototype)`, `Object.assign({}, base)`. Of what
    /// another function is given, what is written there.
    fn give_result(&self, owner: &str, call: Node<'_>, parts: &mut Told) {
        let field = |name| call.child_by_field_name(name);
        let function = field("function").map_or(String::new(), |function| self.text(function));
        let mut given = field("arguments").map_or(Vec::new(), given_to);
        let name = function.rsplit('.').next().unwrap_or(&function);
        let mut had = Had::Given;
        if function == "Object.create" {
            // The second one describes properties.
            given.truncate(1);
            had = Had::Inherited;
        } else if name != "assign" && !MERGING.contains(&name) {
            parts.add(owner, had, call, ANY_PART);
            given.retain(|value| object_of(*value, self.source).is_some());
        }
        for value in given {
            self.give(owner, value, (WHOLE_MODULE, had), parts);
        }
    }

    /// `util.inherits(Valve, Pump)`, `Object.assign(Valve.prototype, base)`.
    fn inheriting_call(&self, call: Node<'_>, parts: &mut Told) {
        let field = |name| call.child_by_field_name(name);
        let (Some(function), Some(arguments)) = (field("function"), field("arguments")) else {
            return;
        };
        let mut given = given_to(arguments);
        // `$.extend(true, Valve.prototype, base)`
        given.retain(|value| !matches!(value.kind(), "true" | "false"));
        let Some((first, others)) = given.split_first() else {
            return;
        };
        let function = self.text(function);
        let name = function.rsplit('.').next().unwrap_or(&function);
        if name.starts_with("definePropert") {
            return;
        }
        let had = if name == "setPrototypeOf" {
            Had::Inherited
        } else {
            Had::Given
        };
        let object = self.of_prototype(*first);
        let object = object.map(|owner| (owner, (WHOLE_MODULE, had)));
        let owner = object.or_else(|| {
            let owner = (first.kind() == "identifier").then(|| self.text(*first))?;
            let is_inheriting = INHERITING.contains(&name)
                || MERGING.contains(&name) && self.types.declares_function(&owner);
            is_inheriting.then_some((owner, (DEFAULT_EXPORT, Had::Inherited)))
        });
        if let Some((owner, how)) = owner {
            for value in others {
                self.give(&owner, *value, how, parts);
            }
        }
    }
}

/// The first name of `path`, and what is read from it.
fn root_of(path: &str) -> (&str, Option<&str>) {
    match path.split_once('.') {
        Some((name, read)) => (name, Some(read)),
        None => (path, None),
    }
}

/// `{3-9}`, for `node` on these lines.
fn lines_of(node: Node<'_>) -> String {
    let line = |position: Point| position.row + 1;
    let (first, last) = (line(node.start_position()), line(node.end_position()));
    format!("{{{first}-{last}}}")
}

/// The values among `arguments`, those of a call.
fn given_to(arguments: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = arguments.walk();
    let given = arguments.named_children(&mut cursor);
    given.filter(|value| !value.is_extra()).collect()
}

#[cfg(test)]
mod tests {
    use super::super::modules::ModuleNames;
    use super::*;
    use crate::pipeline::parser::test_utils::{parse_javascript_snippet, parse_typescript_snippet};

    /// The parts `code` tells, as a file of JavaScript and one of TypeScript.
    fn told(code: &str) -> [Vec<String>; 2] {
        let trees = [
            ("javascript", parse_javascript_snippet(code)),
            ("typescript", parse_typescript_snippet(code)),
        ];
        trees.map(|(language, tree)| {
            let (tree, source) = (tree.expect("the tree"), code.as_bytes());
            let names = ModuleNames::of(tree.root_node(), source, "a.js");
            let types = DeclaredTypes::of(language, tree.root_node(), source);
            parts(tree.root_node(), source, &names.imported, &types)
        })
    }

    #[test]
    fn the_parts_of_objects_and_prototypes_are_told() {
        for (code, expected) in [
            ("const a = { b() {} };", &["a.*="][..]),
            (
                "import lib, { base as it, make } from './lib';\nimport * as all from './all';\n\
                 export const a = Object.freeze({ ...lib, ...it, ...make(), ...own, ...own.x });",
                &[
                    "a.*=",
                    "a.*=?",
                    "a.*=own",
                    "a.*=./lib#make()",
                    "a.*=./lib#base",
                    "a.*=./lib#default",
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
            ("A.prototype = make();", &["A.*=?"]),
            ("A.prototype.b = B.prototype.b;", &["A.*=?"]),
            ("A.prototype.b = function () {};", &[]),
            ("require('util').inherits(A, B);", &["A.*=B"]),
            (
                "(function (Base) { __extends(A, Base); })(B);",
                &["A.*=Base"],
            ),
            ("const a = { ...B.prototype };", &["a.*=", "a.*=B"]),
            ("Object.assign(a, b); a.prototypes = c;", &[]),
            ("function A() {} _extends(A, B); extend(c, B);", &["A.*=B"]),
            // With the lines of the objects written for the prototype, and of
            // the functions written in them, those of an object there aside.
            (
                "A.fn = A.prototype = {\n  b() {},\n  ...c };",
                &["A.*=b{2-2}", "A.*={1-3}", "A.*=c"],
            ),
            (
                "Object.assign(A.prototype, B.prototype, c, { d() {} });",
                &["A.*=d{1-1}", "A.*={1-1}", "A.*=c", "A.*=B"],
            ),
            (
                "A.prototype = Object.assign(Object.create(B.prototype), {\n  b: () => 1\n});",
                &["A.*=b{2-2}", "A.*={1-3}", "A.*=B"],
            ),
            (
                "A.prototype = {\n  'b d':\n    function () {},\n  e: { f() {} }, g: 1 };",
                &["A.*=b d{2-3}", "A.*={1-4}"],
            ),
            (
                "A.prototype = $.extend(true, {}, c, { b() {} });",
                &["A.*=b{1-1}", "A.*={1-1}", "A.*=c"],
            ),
            (
                "A.prototype = make(c, { b() {} });",
                &["A.*=b{1-1}", "A.*={1-1}", "A.*=?"],
            ),
            // The parent comes last, wherever it is told, and what is given
            // later hides what was given before.
            (
                "Object.assign(A.prototype, c, own); inherits(A, B);",
                &["A.*=own", "A.*=c", "A.*=B"],
            ),
            (
                "Object.setPrototypeOf(A.prototype, B.prototype); Object.assign(A.prototype, c);",
                &["A.*=c", "A.*=B"],
            ),
            (
                "Object.assign(A.prototype, c); Object.assign(A.prototype, own, c);",
                &["A.*=c", "A.*=own"],
            ),
            ("A.prototype = { constructor: A };", &[]),
            // The object describes a property.
            (
                "Object.defineProperty(A.prototype, 'b', { get() { return 1; } });",
                &[],
            ),
        ] {
            // The file declares `B`, `c` and `own`.
            let code = format!("{code}\nfunction B() {{}}\nlet c, own;");
            for told in told(&code) {
                assert_eq!(told, expected, "{code}");
            }
        }
    }

    /// Issue #253: what a package or the platform has is no part a file
    /// declares, and a script may name what another one does.
    #[test]
    fn the_parts_of_others_are_told_apart() {
        for (code, expected) in [
            ("const B = require('b'); inherits(A, B);", "A.*=b#default"),
            ("inherits(A, require('b'));", "A.*=b#default"),
            ("inherits(A, require('b').B);", "A.*=b#B"),
            ("const b = require('b'); inherits(A, b.B);", "A.*=b#B"),
            ("const b = require('b'); inherits(A, b.c.B);", "A.*=b#c.B"),
            ("import { b } from 'b'; inherits(A, b.B);", "A.*=b#b.B"),
            (
                "import b from './b'; A.prototype = new b.B();",
                "A.*=./b#default.B",
            ),
            (
                "const b = require('b'); Object.assign(A.prototype, b);",
                "A.*=b#*",
            ),
            (
                "const b = require('b'); Object.assign(A.prototype, b.prototype);",
                "A.*=b#default",
            ),
            (
                "const { b: { B } } = require('b'); inherits(A, B);",
                "A.*=b#?",
            ),
            ("inherits(A, Error);", "A.*=<Error>"),
            ("A.prototype = Object.create(Tank.prototype);", "A.*=<Tank>"),
            ("inherits(A, Phaser.Sprite);", "A.*=<Phaser.Sprite>"),
            ("inherits(A, window.B);", "A.*=?"),
            (
                "window.B = class {}; B.prototype.b = 1; inherits(A, B);",
                "A.*=B",
            ),
            (
                "(function () { function B() {} })(); inherits(A, B);",
                "A.*=B",
            ),
            ("A.prototype = Object.create(null);", ""),
            // What a variable is given, where it is read.
            (
                "const b = require('b'); const B = b.B; inherits(A, B);",
                "A.*=b#B",
            ),
            (
                "const b = require('b'); const { B, c: { C } } = b; inherits(A, B);",
                "A.*=b#B",
            ),
            (
                "const b = require('b'), c = b, B = c.B; A.prototype = new B();",
                "A.*=b#B",
            ),
            (
                "const b = require('b'), it = b.prototype; A.prototype = Object.create(it);",
                "A.*=b#default",
            ),
            (
                "function B() {} const it = B.prototype; A.prototype = Object.create(it);",
                "A.*=B",
            ),
            ("function B() {} const C = B; inherits(A, C);", "A.*=B"),
            ("const B = Error; inherits(A, B);", "A.*=<Error>"),
            (
                "const B = Error; (function () { function B() {} inherits(A, B); })();",
                "A.*=B",
            ),
            ("const B = make(); inherits(A, B);", "A.*=B"),
            ("var B = B; inherits(A, B);", "A.*=B"),
            // The file is a module: it sees no name of another script.
            ("import b from 'b'; inherits(A, Error);", ""),
        ] {
            let expected: Vec<&str> = expected.split(' ').filter(|it| !it.is_empty()).collect();
            for told in told(code) {
                assert_eq!(told, expected, "{code}");
            }
        }
    }
}
