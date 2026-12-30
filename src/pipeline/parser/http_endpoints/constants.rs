//! Compile-time string constants of one Java/Kotlin file, so routes built
//! from them (`@Path(ITEMS)`, `@GetMapping(Api.BASE + "/{id}")`) resolve.
//!
//! Each type of a file may have a `BASE` of its own, and so may another file:
//! a name is looked for from the type it is written in outwards, as compilers
//! do, then through the imports of the file and in what it declares outside
//! any type (issue #283). What none of these has leads to another file
//! ([`super::cross_file`]), whatever constants of that name this one has
//! (issue #279).

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use tree_sitter::Node;

use super::annotation::{
    JvmLanguage, concatenate, is_qualified_name, mask_comments, parse_annotation,
};
use crate::models::ImportScope;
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

/// The place of a type among those of its file.
type TypeIndex = usize;

/// The place of a constant among those of its file.
type ConstantIndex = usize;

/// The file itself, which has what it declares outside any type.
const FILE: TypeIndex = 0;

/// How many types are read to find what one inherits.
const MAX_HIERARCHY: usize = 16;

/// Rounds of evaluation, so constants built from other constants of the
/// same file, and types named by what others inherit, resolve whatever their
/// declaration order.
const MAX_ROUNDS: usize = 4;

/// The longest string a class file holds. Without a limit, a few constants
/// built from two times the one before fill the memory.
pub(super) const MAX_VALUE_BYTES: usize = 65_535;

/// A type of a file, or the file.
#[derive(Default)]
struct Type {
    /// The package, for the file.
    fqn: String,
    /// The one around it.
    outer: TypeIndex,
    bytes: Range<usize>,
    types: HashMap<String, TypeIndex>,
    constants: HashMap<String, ConstantIndex>,
    /// The object whose constants and types a Kotlin class has too.
    companion: Option<TypeIndex>,
    /// The types it has the constants and the types of, as they are written.
    /// A Kotlin class has none from the interfaces it implements.
    supertypes: Vec<String>,
    /// It and those of the file it inherits from, the nearest first.
    hierarchy: Vec<TypeIndex>,
}

/// A constant, or a name `@Value` gives a property of the configuration.
pub(super) struct Constant {
    declared_in: TypeIndex,
    pub(super) is_private: bool,
    /// Its text, comments aside.
    initializer: String,
    /// Its value, with the names of the constants of other files it is built
    /// from: `<Api.BASE>/items`. `None` when it is built from anything else
    /// the file does not tell (`System.getenv("ROOT")`), or is too long.
    pub(super) value: Option<String>,
}

/// The string constants of one file: Java `static final` fields and interface
/// constants, Kotlin `const val`.
pub(crate) struct FileConstants {
    pub(super) imports: Arc<ImportScope>,
    /// In the order of the file, each after the one around it.
    types: Vec<Type>,
    constants: Vec<Constant>,
}

impl Default for FileConstants {
    fn default() -> Self {
        Self::new(ImportScope::default())
    }
}

impl FileConstants {
    fn new(imports: ImportScope) -> Self {
        let file = Type {
            fqn: imports.package.clone().unwrap_or_default(),
            ..Type::default()
        };
        let mut constants = Self {
            imports: Arc::new(imports),
            types: Vec::new(),
            constants: Vec::new(),
        };
        constants.add_type(file);
        constants
    }

    pub(super) fn package(&self) -> &str {
        self.imports.package.as_deref().unwrap_or_default()
    }

    /// The constant whose FQN is `fqn`, when the file declares it. No other
    /// file, unless `is_own`, sees a private one.
    pub(super) fn member(&self, fqn: &str, is_own: bool) -> Option<&Constant> {
        let constant = self.constant_at(FILE, self.path_of(fqn)?)?;
        Some(&self.constants[constant]).filter(|constant| is_own || !constant.is_private)
    }

    /// The FQN of the type declaring `constant`, one of the file.
    pub(super) fn type_of(&self, constant: &Constant) -> &str {
        &self.types[constant.declared_in].fqn
    }

    /// What `path` may name, written in the type whose FQN is `within`, among
    /// what this one and those around it have from types of other files:
    /// `Base.API` for `API`, with `class Paths extends Base`.
    pub(super) fn inherited_names(&self, within: &str, path: &str) -> Vec<String> {
        let place = self.place_of(within).0;
        self.around(place)
            .flat_map(|heir| self.in_foreign_supertypes(heir, path))
            .collect()
    }

    /// What the constant `fqn` may be among what the innermost type of the file
    /// around it, if any, has from types of other files: `Base.API` for
    /// `com.x.Paths.API`. And whether this type is the one it is in.
    pub(super) fn inherited_members(&self, fqn: &str) -> Option<(bool, Vec<String>)> {
        match self.place_of(fqn) {
            (FILE, _) => None,
            (heir, path) => {
                let names = self.in_foreign_supertypes(heir, path).collect();
                Some((!path.contains('.'), names))
            }
        }
    }

    /// `path` in each type of another file, as it is written, that the one at
    /// `heir` or one of the file it inherits from is declared with.
    fn in_foreign_supertypes(&self, heir: TypeIndex, path: &str) -> impl Iterator<Item = String> {
        let hierarchy = self.types[heir].hierarchy.iter();
        hierarchy
            .flat_map(|&ty| self.supertypes_of(&self.types[ty]))
            .filter(|(_, supertype)| supertype.is_none())
            .map(move |(supertype, _)| member_of(supertype, path))
    }

    /// Makes what is declared outside any type a member of `class` too.
    pub(super) fn name_file(&mut self, class: String) {
        self.types[FILE].types.insert(class, FILE);
    }

    /// What names stand for in the type whose FQN is `fqn`.
    pub(super) fn in_type(&self, fqn: &str, language: JvmLanguage) -> Scope<'_> {
        self.scope(self.place_of(fqn).0, language)
    }

    /// What names stand for at `byte`.
    pub(super) fn at(&self, byte: usize, language: JvmLanguage) -> Scope<'_> {
        self.scope(self.type_at(byte), language)
    }

    fn scope(&self, place: TypeIndex, language: JvmLanguage) -> Scope<'_> {
        Scope {
            seen: Some((self, place)),
            language,
        }
    }

    /// The innermost type around `byte`.
    fn type_at(&self, byte: usize) -> TypeIndex {
        let started = self.types.partition_point(|ty| ty.bytes.start <= byte);
        let mut place = started.saturating_sub(1);
        while place != FILE && self.types[place].bytes.end <= byte {
            place = self.types[place].outer;
        }
        place
    }

    /// Gives the constant `name` of the type around `byte` a `value` told by
    /// `@Value`. Several of one name are the parameters of several methods:
    /// which of them is meant is not told.
    pub(super) fn add_value(&mut self, byte: usize, name: &str, value: String) {
        let place = self.type_at(byte);
        match self.types[place].constants.get(name) {
            Some(&index) => {
                let constant = &mut self.constants[index];
                constant.value = constant.value.take().filter(|other| *other == value);
            }
            None => self.add_constant(
                name.to_string(),
                Constant {
                    declared_in: place,
                    is_private: false,
                    initializer: String::new(),
                    value: Some(value),
                },
            ),
        }
    }

    fn add_type(&mut self, mut ty: Type) -> TypeIndex {
        let index = self.types.len();
        ty.hierarchy.push(index);
        self.types.push(ty);
        index
    }

    fn add_constant(&mut self, name: String, constant: Constant) {
        let names = &mut self.types[constant.declared_in].constants;
        names.insert(name, self.constants.len());
        self.constants.push(constant);
    }

    /// The path in the file of what has the FQN `fqn`.
    fn path_of<'n>(&self, fqn: &'n str) -> Option<&'n str> {
        match self.package() {
            "" => Some(fqn),
            package => fqn.strip_prefix(package)?.strip_prefix('.'),
        }
    }

    /// The innermost type of the file that `fqn` goes through, and the names
    /// that are left from there.
    fn place_of<'n>(&self, fqn: &'n str) -> (TypeIndex, &'n str) {
        let mut place = FILE;
        let mut rest = self.path_of(fqn).unwrap_or_default();
        loop {
            let (name, after) = rest.split_once('.').unwrap_or((rest, ""));
            match self.type_in(place, name) {
                Some(ty) => (place, rest) = (ty, after),
                None => return (place, rest),
            }
        }
    }

    /// The types whose members the one at `place` has, the nearest first, and
    /// whether they are its own, private ones included.
    fn parts_of(&self, place: TypeIndex) -> impl Iterator<Item = (&Type, bool)> {
        self.types[place].hierarchy.iter().flat_map(move |&index| {
            let ty = &self.types[index];
            let companion = ty.companion.map(|companion| &self.types[companion]);
            let parts = std::iter::once(ty).chain(companion);
            parts.map(move |part| (part, index == place))
        })
    }

    fn type_in(&self, place: TypeIndex, name: &str) -> Option<TypeIndex> {
        self.parts_of(place)
            .find_map(|(part, _)| part.types.get(name).copied())
    }

    fn constant_in(&self, place: TypeIndex, name: &str) -> Option<ConstantIndex> {
        self.parts_of(place).find_map(|(part, is_own)| {
            let constant = part.constants.get(name).copied();
            constant.filter(|&index| is_own || !self.constants[index].is_private)
        })
    }

    /// The constant `name` the type at `place` has from another one.
    fn inherited_constant(&self, place: TypeIndex, name: &str) -> Option<ConstantIndex> {
        let mut inherited = self.parts_of(place).filter(|(_, is_own)| !is_own);
        inherited.find_map(|(part, _)| part.constants.get(name).copied())
    }

    /// The type `path` leads to from the one at `place`.
    fn type_path(&self, place: TypeIndex, path: &str) -> Option<TypeIndex> {
        path.split('.')
            .try_fold(place, |place, name| self.type_in(place, name))
    }

    /// The constant `path` leads to from the type at `place`.
    fn constant_at(&self, place: TypeIndex, path: &str) -> Option<ConstantIndex> {
        match path.rsplit_once('.') {
            Some((owner, name)) => self.constant_in(self.type_path(place, owner)?, name),
            None => self.constant_in(place, path),
        }
    }

    /// The types around what is written in the one at `place`, the innermost
    /// first, the file aside.
    fn around(&self, place: TypeIndex) -> impl Iterator<Item = TypeIndex> {
        std::iter::successors(Some(place), |&place| Some(self.types[place].outer))
            .take_while(|&place| place != FILE)
    }

    /// The innermost type around `place` that `path` names.
    fn type_around(&self, place: TypeIndex, path: &str) -> Option<TypeIndex> {
        let name = path.rsplit('.').next()?;
        let declared = |ty: TypeIndex| self.types[self.types[ty].outer].types.get(name);
        self.around(place).find(|ty| declared(*ty) == Some(ty))
    }

    /// What `path` leads to where it is written, in the type at `place`, when
    /// the file declares it. `lead` follows a path from a type.
    ///
    /// The innermost type having the first name of the path is the only one
    /// looked in, and so is what the file imports that name from.
    fn named(
        &self,
        path: &str,
        place: TypeIndex,
        lead: impl Fn(TypeIndex, &str) -> Option<usize>,
    ) -> Option<usize> {
        let (first, rest) = path.split_at(path.find('.').unwrap_or(path.len()));
        let has_first = |place: &TypeIndex| match rest {
            "" => lead(*place, first).is_some(),
            _ => self.type_in(*place, first).is_some(),
        };
        if let Some(around) = self.around(place).find(has_first) {
            return lead(around, path);
        }
        let absolute = |fqn: &str| lead(FILE, self.path_of(fqn)?);
        if let Some(imported) = self.imports.imported_member(first) {
            return absolute(&format!("{imported}{rest}"));
        }
        let found = lead(FILE, path).or_else(|| absolute(path));
        // A path may start with a type of the package that another file
        // declares, which comes before those imported on demand.
        if found.is_some() || !rest.is_empty() {
            return found;
        }
        let mut on_demand = self.imports.static_wildcards.iter();
        on_demand.find_map(|owner| absolute(&member_of(owner, path)))
    }

    /// Finds the types each one inherits from, which may be named by what
    /// those around it inherit.
    fn inherit(&mut self) {
        for _ in 0..MAX_ROUNDS {
            let supertypes = self.types.iter().map(|ty| self.supertypes_of(ty));
            let supertypes: Vec<Vec<TypeIndex>> = supertypes
                .map(|named| named.filter_map(|(_, supertype)| supertype).collect())
                .collect();
            let mut is_over = true;
            for (index, ty) in self.types.iter_mut().enumerate() {
                let hierarchy = hierarchy_of(index, &supertypes);
                is_over &= hierarchy == ty.hierarchy;
                ty.hierarchy = hierarchy;
            }
            if is_over {
                break;
            }
        }
    }

    /// The types `ty` is declared with, which are named from outside it: as
    /// they are written, with the one of the file each is.
    fn supertypes_of<'a>(
        &'a self,
        ty: &'a Type,
    ) -> impl Iterator<Item = (&'a str, Option<TypeIndex>)> {
        let lead = |place, path: &str| self.type_path(place, path);
        let supertypes = ty.supertypes.iter();
        supertypes.map(move |path| (path.as_str(), self.named(path, ty.outer, lead)))
    }

    /// Gives every constant its value.
    fn evaluate(&mut self, language: JvmLanguage) {
        for _ in 0..MAX_ROUNDS {
            let mut is_over = true;
            for index in 0..self.constants.len() {
                let constant = &self.constants[index];
                if constant.value.is_none() {
                    let value = self.evaluated(constant, language);
                    is_over &= value.is_none();
                    self.constants[index].value = value;
                }
            }
            if is_over {
                break;
            }
        }
    }

    /// The value of `constant`, unless it is built from one of the file not
    /// known yet or from what is no constant.
    fn evaluated(&self, constant: &Constant, language: JvmLanguage) -> Option<String> {
        let scope = self.scope(constant.declared_in, language);
        let is_told = Cell::new(true);
        let value = concatenate(&constant.initializer, language, &|name| {
            let value = scope.constant(name)?.value.as_deref();
            is_told.set(is_told.get() && value.is_some());
            value
        });
        let is_told = is_told.get()
            && value.len() <= MAX_VALUE_BYTES
            && unknown_parts(&value).all(is_qualified_name);
        is_told.then_some(value)
    }
}

/// The type at `place` and those it inherits from, the nearest first, each
/// having `supertypes`.
fn hierarchy_of(place: TypeIndex, supertypes: &[Vec<TypeIndex>]) -> Vec<TypeIndex> {
    let mut hierarchy = vec![place];
    let mut next = 0;
    while let Some(&read) = hierarchy.get(next) {
        for supertype in &supertypes[read] {
            if hierarchy.len() < MAX_HIERARCHY && !hierarchy.contains(supertype) {
                hierarchy.push(*supertype);
            }
        }
        next += 1;
    }
    hierarchy
}

/// What the names of constants stand for in a place of a file.
#[derive(Clone, Copy)]
pub(crate) struct Scope<'a> {
    /// The constants of the file and the innermost type around the place.
    /// `None` where no name stands for one.
    seen: Option<(&'a FileConstants, TypeIndex)>,
    pub(super) language: JvmLanguage,
}

impl From<JvmLanguage> for Scope<'_> {
    fn from(language: JvmLanguage) -> Self {
        Self {
            seen: None,
            language,
        }
    }
}

impl<'a> Scope<'a> {
    /// The constant `path` names, when the file declares it.
    pub(super) fn constant(self, path: &str) -> Option<&'a Constant> {
        let (file, place) = self.seen?;
        let constant = file.named(path, place, |place, path| file.constant_at(place, path))?;
        Some(&file.constants[constant])
    }

    /// The value of the constant `path` names, when the file tells it.
    pub(super) fn value(self, path: &str) -> Option<&'a str> {
        self.constant(path)?.value.as_deref()
    }

    /// The scope of the annotations of the type around this one, which are
    /// outside it.
    pub(super) fn outside(self) -> Self {
        let seen = self.seen;
        Self {
            seen: seen.map(|(file, place)| (file, file.types[place].outer)),
            ..self
        }
    }

    /// The constant `name` of an object: `this`, `Client.this`, or `super` for
    /// what the type inherits.
    pub(super) fn constant_of(self, object: &str, name: &str) -> Option<&'a Constant> {
        let (file, place) = self.seen?;
        let constant = match object.rsplit_once('.') {
            Some((outer, _)) => file.constant_in(file.type_around(place, outer)?, name),
            None if object == "super" => file.inherited_constant(place, name),
            None => file.constant_in(place, name),
        }?;
        Some(&file.constants[constant])
    }
}

/// The path of what `owner`, a package or a type, declares as `name`.
pub(super) fn member_of(owner: &str, name: &str) -> String {
    if owner.is_empty() {
        name.to_string()
    } else {
        format!("{owner}.{name}")
    }
}

/// The package, or the type, that declares what has the FQN `fqn`, and its
/// name there: (`com.x`, `Api`) for `com.x.Api`.
pub(super) fn split_package(fqn: &str) -> (&str, &str) {
    fqn.rsplit_once('.').unwrap_or(("", fqn))
}

/// The constants of the file `root` is the tree of.
pub(crate) fn extract_string_constants(
    root: Node<'_>,
    source: &[u8],
    lang_name: &str,
) -> FileConstants {
    let imports = match lang_name {
        "kotlin" => kotlin::extract_import_scope(root, source),
        _ => java::extract_import_scope(root, source),
    };
    let mut constants = FileConstants::new(imports);
    collect(root, source, lang_name, FILE, &mut constants);
    constants.inherit();
    constants.evaluate(JvmLanguage::of(lang_name));
    constants
}

/// The expressions `value` has in the place of what they stand for: `Api.BASE`
/// for `<Api.BASE>/items`.
fn unknown_parts(value: &str) -> impl Iterator<Item = &str> {
    let parts = value.split('<').skip(1);
    parts.map(|part| part.split_once('>').map_or("", |(expr, _)| expr))
}

/// Adds to `out` what `node` declares in the type at `place`.
fn collect(
    node: Node<'_>,
    source: &[u8],
    lang_name: &str,
    place: TypeIndex,
    out: &mut FileConstants,
) {
    let mut place = place;
    match (lang_name, node.kind()) {
        ("java", "field_declaration" | "constant_declaration") => {
            java_constants(node, source, place, out);
        }
        ("kotlin", "property_declaration") => kotlin_constant(node, source, place, out),
        (_, kind) if TYPES.contains(&kind) => {
            place = declare_type(node, source, lang_name, place, out);
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect(child, source, lang_name, place, out);
    }
}

/// Adds to `out` the type `node` declares in the one at `outer`, and returns
/// its place.
fn declare_type(
    node: Node<'_>,
    source: &[u8],
    lang_name: &str,
    outer: TypeIndex,
    out: &mut FileConstants,
) -> TypeIndex {
    let name = node.child_by_field_name("name");
    let name = name.map_or_else(|| "Companion".to_string(), |name| node_text(name, source));
    let place = out.add_type(Type {
        fqn: member_of(&out.types[outer].fqn, &name),
        outer,
        bytes: node.byte_range(),
        supertypes: match lang_name {
            "kotlin" => kotlin::superclass_of(node, source),
            _ => supertypes(node, source),
        },
        ..Type::default()
    });
    out.types[outer].types.entry(name).or_insert(place);
    if node.kind() == "companion_object" {
        out.types[outer].companion = Some(place);
    }
    place
}

/// `static final String X = ...;` and interface constants (implicitly
/// static final).
fn java_constants(node: Node<'_>, source: &[u8], place: TypeIndex, out: &mut FileConstants) {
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
            let constant = Constant {
                declared_in: place,
                is_private: has_word(&modifiers, "private"),
                initializer: initializer(value.byte_range(), source, JvmLanguage::Java),
                value: None,
            };
            out.add_constant(node_text(name, source), constant);
        }
    }
}

/// The expression at `range`, its comments blanked out.
fn initializer(range: Range<usize>, source: &[u8], language: JvmLanguage) -> String {
    let text = std::str::from_utf8(&source[range]).unwrap_or_default();
    mask_comments(text, language).0
}

/// `const val X = ...` at top level, in an object or in a companion object.
fn kotlin_constant(node: Node<'_>, source: &[u8], place: TypeIndex, out: &mut FileConstants) {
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
    let constant = Constant {
        declared_in: place,
        is_private: has_word(&modifiers, "private"),
        initializer: initializer(value, source, JvmLanguage::Kotlin),
        value: None,
    };
    out.add_constant(node_text(name, source), constant);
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
        .and_then(|annotation| annotation.property(&["value", "name"]));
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
