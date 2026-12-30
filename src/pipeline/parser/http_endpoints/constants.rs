//! Compile-time string constants of one Java/Kotlin file, so routes built
//! from them (`@Path(ITEMS)`, `@GetMapping(Api.BASE + "/{id}")`) resolve.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;

use tree_sitter::Node;

use super::annotation::{
    JvmLanguage, StringConstants, concatenate, is_qualified_name, mask_comments, parse_annotation,
};
use crate::pipeline::parser::declared_types::java::supertypes;
use crate::pipeline::parser::languages::{java, kotlin};
use crate::pipeline::parser::utils::node_text;

/// The declarations of types, in Java and in Kotlin.
const TYPES: &[&str] = &[
    "annotation_type_declaration",
    "class_declaration",
    "companion_object",
    "enum_declaration",
    "interface_declaration",
    "object_declaration",
    "record_declaration",
];

/// A declared constant before evaluation.
struct RawConstant {
    /// The paths of the types of the file that have it (`Outer.Api`): the one
    /// declaring it, `""` outside any, then those inheriting it.
    owners: Vec<String>,
    name: String,
    /// Its text, comments aside.
    initializer: String,
}

/// How many names shorter than its whole path a constant has: a file may nest
/// a type in another a thousand times.
const MAX_SHORT_NAMES: usize = 8;

impl RawConstant {
    /// What its file, of `package`, names it by: `BASE`, `Api.BASE`,
    /// `Outer.Api.BASE` and `com.qa.Outer.Api.BASE`.
    fn names(&self, package: &str) -> Vec<String> {
        let mut names = Vec::new();
        for owner in &self.owners {
            let path = member_of(owner, &self.name);
            let dots = path.rmatch_indices('.').take(MAX_SHORT_NAMES);
            names.extend(dots.map(|(dot, _)| path[dot + 1..].to_string()));
            names.push(member_of(package, &path));
            names.push(path);
        }
        names
    }
}

/// What a file declares, before evaluation.
#[derive(Default)]
struct Declared {
    constants: Vec<RawConstant>,
    /// The paths of its types.
    types: HashSet<String>,
    /// The paths of the types that have the constants of another one too, and
    /// the name they give it: a subtype in Java, the class of a companion
    /// object in Kotlin.
    heirs: Vec<(String, String)>,
}

impl Declared {
    /// The constants, each with the types that inherit it. One that a type
    /// declares hides those it would inherit under the same name.
    fn inherited(self) -> Vec<RawConstant> {
        let mut heirs: HashMap<&String, Vec<&String>> = HashMap::new();
        for (heir, parent) in &self.heirs {
            if let Some(parent) = type_named(parent, heir, &self.types) {
                heirs.entry(parent).or_default().push(heir);
            }
        }
        let mut constants = self.constants;
        let mut had: HashSet<String> = constants
            .iter()
            .flat_map(|c| c.owners.iter().map(|owner| member_of(owner, &c.name)))
            .collect();
        for constant in &mut constants {
            let mut next = 0;
            while let Some(owner) = constant.owners.get(next) {
                let heirs = heirs.get(owner).into_iter().flatten();
                let new = heirs.filter(|heir| had.insert(member_of(heir, &constant.name)));
                let new: Vec<String> = new.map(|heir| heir.to_string()).collect();
                constant.owners.extend(new);
                next += 1;
            }
        }
        constants
    }
}

/// The path among `types` of the one the declaration of the type at `path`
/// names `name`: a type around it, or beside one of these.
fn type_named<'a>(name: &str, path: &str, types: &'a HashSet<String>) -> Option<&'a String> {
    let mut scope = path;
    while !scope.is_empty() {
        scope = scope.rsplit_once('.').map_or("", |(outer, _)| outer);
        if let Some(found) = types.get(&member_of(scope, name)) {
            return Some(found);
        }
    }
    None
}

/// The path of what `owner`, a package or a type, declares as `name`.
pub(super) fn member_of(owner: &str, name: &str) -> String {
    if owner.is_empty() {
        name.to_string()
    } else {
        format!("{owner}.{name}")
    }
}

/// Rounds of evaluation, so constants built from other constants of the
/// same file resolve whatever their declaration order.
const MAX_ROUNDS: usize = 4;

/// The string constants of one file (see [`extract_string_constants`]) whose
/// value it tells alone, with those declared outside any type apart: only
/// these are visible by their bare name from other files (Kotlin top-level
/// `const val`).
pub(crate) struct FileConstants {
    pub(crate) values: StringConstants,
    pub(crate) top_level: StringConstants,
    pub(crate) package: String,
}

/// Every string constant of the file: Java `static final` fields and interface
/// constants, Kotlin `const val`. Its keys are its name and every path the file
/// may write before it (`Api.BASE`, `com.qa.Api.BASE`), a type inheriting it
/// included. A path that is no key leads to another file, whatever constants of
/// that name this one has (issue #279).
///
/// A value holds the names of the constants of other files it is built from:
/// `<Api.BASE>/items`. A constant built from anything else the file does not
/// tell (`System.getenv("ROOT")`) is left out.
pub(crate) fn extract_string_constants(
    root: Node<'_>,
    source: &[u8],
    lang_name: &str,
) -> StringConstants {
    let package = package_of(root, source, lang_name);
    let raw = declared_constants(root, source, lang_name);
    evaluate(&raw, &package, JvmLanguage::of(lang_name))
}

/// [`extract_string_constants`] for the other files to read.
pub(crate) fn extract_file_constants(
    root: Node<'_>,
    source: &[u8],
    lang_name: &str,
) -> FileConstants {
    let language = JvmLanguage::of(lang_name);
    let package = package_of(root, source, lang_name);
    let raw = declared_constants(root, source, lang_name);
    let mut values = evaluate(&raw, &package, language);
    let top_level = raw
        .iter()
        .filter(|constant| constant.owners.iter().any(String::is_empty))
        .filter_map(|constant| {
            let value = concatenate(&constant.initializer, language, &values);
            is_known(&value).then(|| (constant.name.clone(), value))
        })
        .collect();
    values.retain(|_, value| is_known(value));
    FileConstants {
        values,
        top_level,
        package,
    }
}

fn package_of(root: Node<'_>, source: &[u8], lang_name: &str) -> String {
    let package = match lang_name {
        "kotlin" => kotlin::extract_package_name(root, source),
        _ => java::extract_package_name(root, source),
    };
    package.unwrap_or_default()
}

fn declared_constants(root: Node<'_>, source: &[u8], lang_name: &str) -> Vec<RawConstant> {
    let mut declared = Declared::default();
    collect(root, source, lang_name, "", &mut declared);
    declared.inherited()
}

/// The values of the constants of a file of `package`, by each of their names.
fn evaluate(raw: &[RawConstant], package: &str, language: JvmLanguage) -> StringConstants {
    let names: Vec<Vec<String>> = raw.iter().map(|c| c.names(package)).collect();
    let own: HashSet<&str> = names.iter().flatten().map(String::as_str).collect();
    let mut homonyms: HashMap<&str, usize> = HashMap::new();
    for constant in raw {
        *homonyms.entry(&constant.name).or_default() += 1;
    }
    let mut constants = StringConstants::new();
    for _ in 0..MAX_ROUNDS {
        let before = constants.len();
        for (constant, names) in raw.iter().zip(&names) {
            let value = concatenate(&constant.initializer, language, &constants);
            let is_foreign = |name: &str| is_qualified_name(name) && !own.contains(name);
            if !unknown_parts(&value).all(is_foreign) {
                continue;
            }
            // A bare name does not tell which constant it is when several have
            // it: one not known yet never stands for the others.
            let has_bare_name = is_known(&value) || homonyms[constant.name.as_str()] == 1;
            let names = names
                .iter()
                .filter(|name| has_bare_name || name.contains('.'));
            constants.extend(names.map(|name| (name.clone(), value.clone())));
        }
        if constants.len() == before {
            break;
        }
    }
    constants
}

/// Whether `value` has no part another file or the configuration tells.
fn is_known(value: &str) -> bool {
    !value.contains('<') && !value.contains("${")
}

/// The expressions `value` has in the place of what they stand for: `Api.BASE`
/// for `<Api.BASE>/items`.
fn unknown_parts(value: &str) -> impl Iterator<Item = &str> {
    let parts = value.split('<').skip(1);
    parts.map(|part| part.split_once('>').map_or("", |(expr, _)| expr))
}

/// Adds to `out` what `node` declares in the type at `path`, `""` outside any.
fn collect(node: Node<'_>, source: &[u8], lang_name: &str, path: &str, out: &mut Declared) {
    let mut declared = None;
    match (lang_name, node.kind()) {
        ("java", "field_declaration" | "constant_declaration") => {
            java_constants(node, source, path, &mut out.constants);
        }
        ("kotlin", "property_declaration") => {
            kotlin_constant(node, source, path, &mut out.constants);
        }
        (_, kind) if TYPES.contains(&kind) => {
            declared = Some(declare_type(node, source, path, out));
        }
        _ => {}
    }
    let path = declared.as_deref().unwrap_or(path);
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect(child, source, lang_name, path, out);
    }
}

/// Adds to `out` the type `node` declares in the one at `outer`, and returns
/// its path.
fn declare_type(node: Node<'_>, source: &[u8], outer: &str, out: &mut Declared) -> String {
    let name = node.child_by_field_name("name");
    let name = name.map_or_else(|| "Companion".to_string(), |name| node_text(name, source));
    let path = member_of(outer, &name);
    if node.kind() == "companion_object" {
        out.heirs.push((outer.to_string(), path.clone()));
    }
    let parents = supertypes(node, source).into_iter();
    out.heirs
        .extend(parents.map(|parent| (path.clone(), parent)));
    out.types.insert(path.clone());
    path
}

/// `static final String X = ...;` and interface constants (implicitly
/// static final).
fn java_constants(node: Node<'_>, source: &[u8], owner: &str, out: &mut Vec<RawConstant>) {
    let is_type_string = node
        .child_by_field_name("type")
        .is_some_and(|t| matches!(node_text(t, source).as_str(), "String" | "java.lang.String"));
    let modifiers = first_child_text(node, "modifiers", source).unwrap_or_default();
    let in_interface = node.kind() == "constant_declaration";
    let is_constant =
        in_interface || (has_word(&modifiers, "static") && has_word(&modifiers, "final"));
    if !is_type_string || !is_constant {
        return;
    }
    let mut cursor = node.walk();
    for declarator in node.children_by_field_name("declarator", &mut cursor) {
        if let (Some(name), Some(value)) = (
            declarator.child_by_field_name("name"),
            declarator.child_by_field_name("value"),
        ) {
            out.push(RawConstant {
                owners: vec![owner.to_string()],
                name: node_text(name, source),
                initializer: initializer(value.byte_range(), source, JvmLanguage::Java),
            });
        }
    }
}

/// The expression at `range`, its comments blanked out.
fn initializer(range: Range<usize>, source: &[u8], language: JvmLanguage) -> String {
    let text = std::str::from_utf8(&source[range]).unwrap_or_default();
    mask_comments(text, language).0
}

/// `const val X = ...` at top level, in an object or in a companion object.
fn kotlin_constant(node: Node<'_>, source: &[u8], owner: &str, out: &mut Vec<RawConstant>) {
    let modifiers = first_child_text(node, "modifiers", source).unwrap_or_default();
    if !has_word(&modifiers, "const") {
        return;
    }
    let mut cursor = node.walk();
    let children: Vec<Node<'_>> = node.children(&mut cursor).collect();
    let child = |kind: &str| children.iter().find(|c| c.kind() == kind);
    let (Some(name), Some(equals), Some(value)) = (
        child("variable_declaration").and_then(|v| v.named_child(0)),
        child("="),
        children.last(),
    ) else {
        return;
    };
    // The dollars before a string (`$$"..."`) are in no node.
    let value = equals.end_byte()..value.end_byte();
    out.push(RawConstant {
        owners: vec![owner.to_string()],
        name: node_text(name, source),
        initializer: initializer(value, source, JvmLanguage::Kotlin),
    });
}

/// The class that what the Kotlin file at `path` declares outside any type
/// belongs to on the JVM: the one `@file:JvmName("Routes")` names, else
/// `RoutesKt` for `routes.kt`.
pub(crate) fn file_class(root: Node<'_>, source: &[u8], path: &Path) -> String {
    let mut cursor = root.walk();
    let given = root
        .children(&mut cursor)
        .filter(|child| child.kind() == "file_annotation")
        .flat_map(|annotation| {
            annotation
                .children(&mut annotation.walk())
                .collect::<Vec<_>>()
        })
        .filter_map(|child| {
            let text = format!("@{}", node_text(child, source));
            parse_annotation(&text, JvmLanguage::Kotlin)
        })
        .find(|annotation| annotation.name == "JvmName")
        .and_then(|annotation| annotation.property(&["value", "name"], &StringConstants::new()));
    if let Some(name) = given {
        return name;
    }
    let stem = path.file_stem().and_then(|stem| stem.to_str());
    let name = stem
        .unwrap_or_default()
        .replace(|c: char| !(c.is_alphabetic() || c.is_ascii_digit()), "_");
    let mut rest = name.chars();
    match rest.next().filter(|first| !first.is_ascii_digit()) {
        Some(first) => format!("{}{}Kt", first.to_uppercase(), rest.as_str()),
        None => format!("_{name}Kt"),
    }
}

fn first_child_text(node: Node<'_>, kind: &str, source: &[u8]) -> Option<String> {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find(|c| c.kind() == kind)
        .map(|c| node_text(c, source))
}

fn has_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .any(|token| token == word)
}
