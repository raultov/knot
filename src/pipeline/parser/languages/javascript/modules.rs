//! The names a JavaScript or TypeScript module has from others: those it
//! imports, and those it exports without declaring them.

use std::collections::HashSet;

use tree_sitter::Node;

use crate::pipeline::parser::utils::node_text;

/// The name a module exports its default export under.
pub(crate) const DEFAULT_EXPORT: &str = "default";

/// What a name bound to a module itself stands for: `import * as db from
/// './db'`, `const db = require('./db')`.
pub(crate) const WHOLE_MODULE: &str = "*";

/// A name of a module that another one declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModuleName {
    /// The name the file gives it.
    pub(crate) local: String,
    /// The specifier of the other module.
    pub(crate) module: String,
    /// The name the other module exports it as, [`DEFAULT_EXPORT`] and
    /// [`WHOLE_MODULE`] included. `None` for a part of what it exports
    /// (`const { db: { open } } = require('./app')`).
    pub(crate) original: Option<String>,
    /// 1-based.
    pub(crate) line: usize,
}

/// The [`ModuleName`]s of a file.
#[derive(Debug, Default)]
pub(crate) struct ModuleNames {
    /// The names it imports or requires.
    pub(crate) imported: Vec<ModuleName>,
    /// Those it exports from elsewhere (`export { a as b } from './c'`), or
    /// under another name than the one declared (`export { a as b }`), which
    /// it then takes from itself.
    pub(crate) reexported: Vec<ModuleName>,
    /// The names of the file it exports apart from their declaration.
    exported: HashSet<String>,
    /// The modules it exports every name of, each after [`WHOLE_MODULE`], and
    /// the one it is exported as after [`DEFAULT_EXPORT`] too.
    given: Vec<(&'static str, String)>,
}

/// Collects the [`ModuleNames`] of a file.
struct Collector<'s> {
    source: &'s [u8],
    /// The specifier of the file itself, from its directory.
    itself: String,
    names: ModuleNames,
}

impl ModuleNames {
    /// Those of the file at `file_path` with the tree `root`.
    pub(crate) fn of(root: Node<'_>, source: &[u8], file_path: &str) -> Self {
        let name = file_path.rsplit(['/', '\\']).next().unwrap_or(file_path);
        let mut collector = Collector {
            source,
            itself: format!("./{name}"),
            names: Self::default(),
        };
        collector.walk(root);
        collector.names
    }

    /// The imported names the file exports in turn.
    pub(crate) fn exports(&self, name: &str) -> bool {
        self.exported.contains(name)
    }

    /// See [`crate::models::ParsedEntity::given_names`].
    pub(crate) fn given(&self) -> Vec<String> {
        let given = self.given.iter();
        let mut given: Vec<String> = given
            .map(|(name, module)| format!("{name}={module}"))
            .collect();
        given.sort();
        given.dedup();
        given
    }
}

/// The names `declaration` destructures from the modules it loads.
pub(super) fn destructured_names(declaration: Node<'_>, source: &[u8]) -> Vec<ModuleName> {
    let mut collector = Collector {
        source,
        itself: String::new(),
        names: ModuleNames::default(),
    };
    let mut cursor = declaration.walk();
    for declarator in declaration.named_children(&mut cursor) {
        let pattern = declarator.child_by_field_name("name");
        if pattern.is_some_and(|pattern| pattern.kind() == "object_pattern") {
            collector.require(declarator);
        }
    }
    collector.names.imported
}

impl Collector<'_> {
    fn walk(&mut self, node: Node<'_>) {
        match node.kind() {
            "import_statement" => self.import(node),
            "export_statement" => self.export(node),
            "variable_declarator" => self.require(node),
            "assignment_expression" => self.assign(node),
            _ => {}
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.walk(child);
        }
    }

    /// The text of a name or of a string, without its quotes.
    fn text(&self, node: Node<'_>) -> String {
        text_of(node, self.source)
    }

    fn name(&self, node: Node<'_>, local: String, module: &str, original: &str) -> ModuleName {
        ModuleName {
            local,
            module: module.to_string(),
            original: Some(original.to_string()),
            line: node.start_position().row + 1,
        }
    }

    fn import(&mut self, statement: Node<'_>) {
        let module = statement.child_by_field_name("source");
        let mut cursor = statement.walk();
        for clause in statement.named_children(&mut cursor) {
            match (clause.kind(), module) {
                ("import_clause", Some(module)) => {
                    let module = self.text(module);
                    self.import_clause(clause, &module);
                }
                // `import db = require('./db')`
                ("import_require_clause", _) => {
                    let name = clause.named_child(0);
                    let module = clause.child_by_field_name("source");
                    if let (Some(name), Some(module)) = (name, module) {
                        let (local, module) = (self.text(name), self.text(module));
                        let whole = self.name(name, local, &module, WHOLE_MODULE);
                        self.names.imported.push(whole);
                    }
                }
                _ => {}
            }
        }
    }

    fn import_clause(&mut self, clause: Node<'_>, module: &str) {
        let mut cursor = clause.walk();
        for part in clause.named_children(&mut cursor) {
            match part.kind() {
                "identifier" => {
                    let default = self.name(part, self.text(part), module, DEFAULT_EXPORT);
                    self.names.imported.push(default);
                }
                "namespace_import" => {
                    if let Some(name) = part.named_child(0) {
                        let whole = self.name(name, self.text(name), module, WHOLE_MODULE);
                        self.names.imported.push(whole);
                    }
                }
                "named_imports" => {
                    let named = self.specifiers(part, module);
                    self.names.imported.extend(named);
                }
                _ => {}
            }
        }
    }

    /// The names of `{ a, b as c }`, in an import or an export of `module`.
    fn specifiers(&self, clause: Node<'_>, module: &str) -> Vec<ModuleName> {
        let mut cursor = clause.walk();
        clause
            .named_children(&mut cursor)
            .filter_map(|specifier| {
                let name = specifier.child_by_field_name("name")?;
                let local = specifier.child_by_field_name("alias").unwrap_or(name);
                Some(self.name(specifier, self.text(local), module, &self.text(name)))
            })
            .collect()
    }

    fn export(&mut self, statement: Node<'_>) {
        let module = statement
            .child_by_field_name("source")
            .map(|module| self.text(module));
        let mut cursor = statement.walk();
        for part in statement.children(&mut cursor) {
            match (part.kind(), &module) {
                // `export * from './db'`
                ("*", Some(module)) => self.names.given.push((WHOLE_MODULE, module.clone())),
                ("export_clause", Some(module)) => {
                    let named = self.specifiers(part, module);
                    self.names.reexported.extend(named);
                }
                ("export_clause", None) => {
                    let itself = self.itself.clone();
                    for name in self.specifiers(part, &itself) {
                        let declared = name.original.clone().unwrap_or_default();
                        self.names.exported.insert(declared.clone());
                        if name.local != declared && name.local != DEFAULT_EXPORT {
                            self.names.reexported.push(name);
                        }
                    }
                }
                ("namespace_export", Some(module)) => {
                    if let Some(name) = part.named_child(0) {
                        let whole = self.name(name, self.text(name), module, WHOLE_MODULE);
                        self.names.reexported.push(whole);
                    }
                }
                // `export default X`, `export = X`
                ("identifier", _) => {
                    self.names.exported.insert(self.text(part));
                }
                _ => {}
            }
        }
    }

    /// `const db = require('./db')`, `const { open: o } = await import('./db')`.
    fn require(&mut self, declarator: Node<'_>) {
        let field = |name| declarator.child_by_field_name(name);
        let (Some(pattern), Some(value)) = (field("name"), field("value")) else {
            return;
        };
        let Some((module, property)) = required(value, self.source) else {
            return;
        };
        let line = declarator.start_position().row + 1;
        let mut bound = Vec::new();
        match pattern.kind() {
            "identifier" => {
                let original = property.unwrap_or_else(|| WHOLE_MODULE.to_string());
                bound.push((self.text(pattern), Some(original)));
            }
            _ => self.pattern(pattern, property.is_none(), &mut bound),
        }
        let names = bound.into_iter().map(|(local, original)| ModuleName {
            local,
            module: module.clone(),
            original,
            line,
        });
        self.names.imported.extend(names);
    }

    /// Each name a destructuring pattern binds, with the property of the
    /// module it reads when `of_module` tells the pattern is one of the
    /// module itself.
    fn pattern(
        &self,
        pattern: Node<'_>,
        of_module: bool,
        bound: &mut Vec<(String, Option<String>)>,
    ) {
        let mut cursor = pattern.walk();
        for part in pattern.named_children(&mut cursor) {
            let field = |name| part.child_by_field_name(name);
            match part.kind() {
                "shorthand_property_identifier_pattern" => {
                    let name = self.text(part);
                    bound.push((name.clone(), of_module.then_some(name)));
                }
                // `{ open = null }`
                "object_assignment_pattern" => {
                    if let Some(name) = field("left") {
                        let name = self.text(name);
                        bound.push((name.clone(), of_module.then_some(name)));
                    }
                }
                "pair_pattern" => {
                    let value = field("value").map(|value| match value.kind() {
                        "assignment_pattern" => value.child_by_field_name("left").unwrap_or(value),
                        _ => value,
                    });
                    match value {
                        Some(value) if value.kind() == "identifier" => {
                            let property = field("key")
                                .filter(|key| of_module && key.kind() != "computed_property_name")
                                .map(|key| self.text(key));
                            bound.push((self.text(value), property));
                        }
                        Some(value) => self.pattern(value, false, bound),
                        None => {}
                    }
                }
                "identifier" => bound.push((self.text(part), None)),
                _ => self.pattern(part, false, bound),
            }
        }
    }

    /// `module.exports = X`, `module.exports = { X, Y: Z }`, `exports.Y = Z`.
    fn assign(&mut self, assignment: Node<'_>) {
        let field = |name| assignment.child_by_field_name(name);
        let (Some(left), Some(right)) = (field("left"), field("right")) else {
            return;
        };
        let target = self.text(left);
        let property = match target.as_str() {
            "module.exports" => None,
            _ => {
                let exported = target
                    .strip_prefix("module.exports.")
                    .or_else(|| target.strip_prefix("exports."));
                let Some(name) = exported.filter(|name| !name.contains(['.', '[', '('])) else {
                    return;
                };
                Some(name.to_string())
            }
        };
        match (property, right.kind()) {
            (Some(property), "identifier") => self.export_as(property, right),
            (None, "identifier") => {
                self.names.exported.insert(self.text(right));
            }
            // `module.exports = require('./db')`
            (None, "call_expression") => {
                if let Some((module, None)) = required(right, self.source) {
                    self.names.given.push((WHOLE_MODULE, module.clone()));
                    self.names.given.push((DEFAULT_EXPORT, module));
                }
            }
            (None, "object") => {
                let mut cursor = right.walk();
                for entry in right.named_children(&mut cursor) {
                    match entry.kind() {
                        // `{ ...require('./db') }`
                        "spread_element" => {
                            let spread = entry.named_child(0);
                            let spread = spread.and_then(|value| required(value, self.source));
                            if let Some((module, None)) = spread {
                                self.names.given.push((WHOLE_MODULE, module));
                            }
                        }
                        "shorthand_property_identifier" => {
                            self.names.exported.insert(self.text(entry));
                        }
                        "pair" => {
                            let field = |name| entry.child_by_field_name(name);
                            if let (Some(key), Some(value)) = (field("key"), field("value"))
                                && key.kind() != "computed_property_name"
                                && value.kind() == "identifier"
                            {
                                self.export_as(self.text(key), value);
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    /// Records that the file exports `declared`, one of its names, as
    /// `exported`.
    fn export_as(&mut self, exported: String, declared: Node<'_>) {
        let name = self.text(declared);
        if exported != name && exported != DEFAULT_EXPORT {
            let itself = self.itself.clone();
            let renamed = self.name(declared, exported, &itself, &name);
            self.names.reexported.push(renamed);
        }
        self.names.exported.insert(name);
    }
}

/// The text of a name or of a string, without its quotes.
fn text_of(node: Node<'_>, source: &[u8]) -> String {
    let text = node_text(node, source);
    if node.kind() == "string" {
        text.trim_matches(['\'', '"']).to_string()
    } else {
        text
    }
}

/// The specifier of the module `value` loads, and the property of it that
/// it reads (`require('./db').open`).
pub(super) fn required(value: Node<'_>, source: &[u8]) -> Option<(String, Option<String>)> {
    match value.kind() {
        "await_expression"
        | "parenthesized_expression"
        | "as_expression"
        | "satisfies_expression"
        | "non_null_expression" => required(value.named_child(0)?, source),
        "member_expression" => {
            let object = value.child_by_field_name("object")?;
            let (module, None) = required(object, source)? else {
                return None;
            };
            let property = text_of(value.child_by_field_name("property")?, source);
            Some((module, Some(property)))
        }
        "call_expression" => {
            let loader = value.child_by_field_name("function")?;
            let loads = match loader.kind() {
                "import" => true,
                "identifier" => node_text(loader, source) == "require",
                _ => false,
            };
            let arguments = value.child_by_field_name("arguments")?;
            let module = arguments.named_child(0)?;
            (loads && module.kind() == "string").then(|| (text_of(module, source), None))
        }
        _ => None,
    }
}

/// Whether `value` is a module or a part of one: `require('./db')`.
pub(crate) fn is_module(value: Node<'_>, source: &[u8]) -> bool {
    required(value, source).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::parser::test_utils::{parse_javascript_snippet, parse_typescript_snippet};

    fn names(code: &str) -> [ModuleNames; 2] {
        [
            parse_javascript_snippet(code),
            parse_typescript_snippet(code),
        ]
        .map(|tree| {
            let tree = tree.expect("the tree");
            ModuleNames::of(tree.root_node(), code.as_bytes(), "src/app.js")
        })
    }

    /// `local = module:original` of each name.
    fn written(names: &[ModuleName]) -> Vec<String> {
        names
            .iter()
            .map(|name| {
                let original = name.original.as_deref().unwrap_or("?");
                format!("{} = {}:{original}", name.local, name.module)
            })
            .collect()
    }

    #[test]
    fn imported_names_keep_what_they_stand_for() {
        for (code, expected) in [
            ("import db from './db';", vec!["db = ./db:default"]),
            ("import * as db from './db';", vec!["db = ./db:*"]),
            (
                "import D, { a, b as c, default as e } from \"./db\";",
                vec![
                    "D = ./db:default",
                    "a = ./db:a",
                    "c = ./db:b",
                    "e = ./db:default",
                ],
            ),
            ("import './db';", vec![]),
            ("const db = require('./db');", vec!["db = ./db:*"]),
            (
                "const open = require('./db').open;",
                vec!["open = ./db:open"],
            ),
            (
                "const { a, b: c, 'd': e, f = null, g: h = 1, i: { j }, ...k } = require('./db');",
                vec![
                    "a = ./db:a",
                    "c = ./db:b",
                    "e = ./db:d",
                    "f = ./db:f",
                    "h = ./db:g",
                    "j = ./db:?",
                    "k = ./db:?",
                ],
            ),
            (
                "async () => { const { a } = await import('./db'); const m = await import('./m'); };",
                vec!["a = ./db:a", "m = ./m:*"],
            ),
            // What a module makes is no name of it.
            (
                "const app = require('./app')(); const c = new (require('./c'))();",
                vec![],
            ),
            ("const app = require(name); const x = load('./x');", vec![]),
        ] {
            for names in names(code) {
                assert_eq!(written(&names.imported), expected, "{code}");
            }
        }
        let [_, typescript] = names("import db = require('./db');");
        assert_eq!(written(&typescript.imported), ["db = ./db:*"]);
    }

    #[test]
    fn exported_names_are_followed_to_their_module() {
        for (code, expected, exported) in [
            (
                "export { a, b as c, default, default as D } from './x';",
                vec![
                    "a = ./x:a",
                    "c = ./x:b",
                    "default = ./x:default",
                    "D = ./x:default",
                ],
                vec![],
            ),
            ("export * as x from './x';", vec!["x = ./x:*"], vec![]),
            ("export * from './x';", vec![], vec![]),
            (
                "export { a, b as c, d as default };",
                vec!["c = ./app.js:b"],
                vec!["a", "b", "d"],
            ),
            ("export default a;", vec![], vec!["a"]),
            ("module.exports = a;", vec![], vec!["a"]),
            (
                "module.exports = { a, b: c, d() {}, e: 1 };",
                vec!["b = ./app.js:c"],
                vec!["a", "c"],
            ),
            (
                "exports.a = a; module.exports.b = c; exports.d.e = f; other.g = h;",
                vec!["b = ./app.js:c"],
                vec!["a", "c"],
            ),
        ] {
            for names in names(code) {
                assert_eq!(written(&names.reexported), expected, "{code}");
                for name in ["a", "b", "c", "d", "f", "h"] {
                    assert_eq!(
                        names.exports(name),
                        exported.contains(&name),
                        "{code}: {name}"
                    );
                }
            }
        }
    }
}
