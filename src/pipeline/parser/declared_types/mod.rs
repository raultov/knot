//! What a file tells of the values its calls are made on.
//!
//! `repo.find()` is bound to the method of the right type only when the type
//! of `repo` is known, and the file often writes it: beside the variable, the
//! parameter or the field, or in the value it starts with (`new Repo()`).
//! One walk over the tree of a file collects those types ([`DeclaredTypes`]),
//! and [`DeclaredTypes::receiver`] gives the text a call carries for the
//! value it is made on:
//!
//! - the type of the value, as the file names it (`Repo`, `Outer.Zeta`), in
//!   angle brackets when it reads as a variable (`<motor_t>`,
//!   `<com.x.Provider>`);
//! - the value as it is written, without arguments, when its type is not
//!   told: `repo`, `this.repo`, `client.newCall()`;
//! - [`BUILTIN_RECEIVER`] for a literal or a value of a type of the
//!   language, and [`UNKNOWN_RECEIVER`] for any other expression.
//!
//! A variable whose type is not told still hides the field of its name, and
//! what the file declares or imports under it: [`UNKNOWN_RECEIVER`] too.

mod classes;
mod cpp;
mod csharp;
mod facts;
pub(crate) mod items;
pub(crate) mod java;
mod javascript;
mod kotlin;
mod python;
mod table;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use tree_sitter::Node;

use crate::models::{
    BUILTIN_RECEIVER, IMPLICIT_OBJECT_RECEIVER, OBJECT_RECEIVER, ObjectTypes, UNKNOWN_RECEIVER,
};
use crate::pipeline::parser::languages::cpp::objc::{container, is_objc};
use crate::pipeline::parser::languages::python::imports_of_functions;
use crate::pipeline::parser::utils::{is_capitalized, node_text};
use classes::Classes;
use items::{Gives, ITEMS, given_by, split_items};
use table::{Binding, Declarations};
pub(crate) use table::{Expression, Read, Table, Told};

/// A value holding others: nothing the repository declares when a method is
/// called on it, but its elements may be of any type.
pub(crate) const CONTAINER: &str = "<builtins>";

/// The segments kept of the path to a value (`a.b().c()`), besides its root.
const MAX_PATH_SEGMENTS: usize = 8;

/// What precedes the type a C++ smart pointer holds, `->` reaching it.
pub(crate) const POINTS_TO: &str = "->";

/// The annotations giving their class a logger named `log`: those of Lombok
/// and of Groovy.
const LOGGING_ANNOTATIONS: [&str; 11] = [
    "CommonsLog",
    "Commons",
    "CustomLog",
    "Flogger",
    "JBossLog",
    "Log",
    "Log4j",
    "Log4j2",
    "PlatformLog",
    "Slf4j",
    "XSlf4j",
];

/// The name every class is recorded under, to find the innermost one.
const ANY_CLASS: &str = "class";

/// The same for the functions.
const ANY_FUNCTION: &str = "function";

/// The name the class of an object without a name is recorded under too, with
/// the types the object is made from.
const OBJECT: &str = "object";

/// The name `this` is declared under in an extension function, with the type
/// it extends, and copied under everywhere (`const that = this`).
pub(crate) const THIS: &str = "this";

/// How many names are read to find the type of a copy, or of an alias.
const MAX_STEPS: usize = 4;

/// What an expression a call is made on is made of.
enum Shape<'t> {
    /// A variable, a type or a module.
    Name(String),
    /// `this`, `self`.
    This,
    /// `super`, `base`.
    Super,
    /// `(x)`, `x!!`, `await x`: the value of the expression inside.
    Same(Node<'t>),
    /// `new Repo()`, `(Repo) x`, `x as Repo`: a value of the type written.
    Of(Node<'t>),
    /// `outer.new Inner()`: one of a type the type of a value declares.
    OfInner(Node<'t>, Node<'t>),
    /// `object.name`.
    Member(Node<'t>, Node<'t>),
    /// `name()`, or `object.name()`.
    Call(Option<Node<'t>>, Node<'t>),
    /// `[object selector]`, a message of Objective-C with its selector.
    Message(Node<'t>, String),
    /// A string, a number.
    Literal,
    /// An array, a map.
    Container,
    /// `items[0]`
    Item(Node<'t>),
    /// No value: `null`, `None`.
    Null,
    Other,
}

/// What the path to a value starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Root {
    /// A variable, a type or a module.
    Named(String),
    /// `this`, as it is written.
    This(String),
    Super,
    /// `name()`.
    Called(String),
    /// A value of the type written, `None` for one a variable may be of any.
    Of(Option<String>),
    Literal,
    Container,
    Unknown,
}

impl Root {
    /// Whether something may tell the type of what is read from it.
    fn is_told(&self) -> bool {
        match self {
            Self::Named(_) | Self::This(_) | Self::Called(_) => true,
            Self::Of(written) => written.is_some(),
            Self::Super | Self::Literal | Self::Container | Self::Unknown => false,
        }
    }
}

/// What a type parameter or an alias of a file is ([`DeclaredTypes::stands_for`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StandsFor {
    /// It is none: a type of its own name.
    Itself,
    /// The type of another name.
    Type(String),
    /// Any type, or one the file does not name.
    Nothing,
}

/// An alias or a type parameter the path of a type starts with.
struct Alias<'p, 't> {
    name: &'p str,
    told: Binding<'t>,
    /// The bytes it is visible in.
    scope: &'t Range<usize>,
    /// The rest of the path: `::iterator`.
    members: &'p str,
}

/// The bytes a declaration of the file itself is visible in.
pub(crate) const FILE: Range<usize> = 0..usize::MAX;

/// The type of what the call of a class at a path creates.
type Creation = fn(&str) -> Option<String>;

/// An object a file writes with its methods: `{ open() {}, close, stop: halt }`.
#[derive(Debug, Default)]
struct Object {
    /// Its first line and its last one.
    lines: (usize, usize),
    /// Its members that are what another name stands for, with that name:
    /// `close`, and `halt` for `stop`.
    given: HashMap<String, String>,
}

/// How a language declares names and writes types.
struct Dialect {
    /// The nodes the variables declared directly in them are visible in.
    blocks: &'static [&'static str],
    /// The functions: what is declared in one is seen there alone, a variable
    /// of Python or a `var` of JavaScript in all of it.
    functions: &'static [&'static str],
    /// Those the members of a class are visible in.
    classes: &'static [&'static str],
    /// The types a class declaration extends, as it names them.
    supertypes: fn(Node<'_>, &[u8]) -> Vec<String>,
    /// Records what a node declares.
    declare: fn(Node<'_>, &Place, &mut Collector<'_>),
    /// The name of the type a node writes: `None` for one a variable takes
    /// from its value (`var`) or that may be anything.
    type_name: fn(Node<'_>, &[u8]) -> Option<String>,
    /// The type a node writes for the items of the container it is of:
    /// `Repo` for `Repo[]`, `List<Repo>`.
    item: for<'t> fn(Node<'t>, &[u8]) -> Option<Node<'t>>,
    /// The shape of an expression this language alone writes that way.
    shape: for<'t> fn(Node<'t>, &[u8]) -> Option<Shape<'t>>,
    /// Where calling a class creates an object of it (`Repo()`), the type a
    /// path to one names (`models.Repo`).
    created: Option<Creation>,
    /// A member is visible by its name alone.
    implicit_this: bool,
    /// A type declared in another one is a member of it: `Outer.Inner`.
    member_types: bool,
    /// So is an alias, of its class or its namespace: `Repo::Ptr`,
    /// `eng::Motors`.
    member_aliases: bool,
    /// A name the file does not declare is one of the language or of the
    /// platform (`console`), or of a file loaded beside it.
    globals: bool,
    /// What a method is called on by its name is a value, never a type.
    only_values: bool,
    /// An object is written with its methods, `{ close() {} }`, and a function
    /// may return one: a value of a type that is not told is known by the call
    /// giving it.
    makers: bool,
}

/// That of a language nothing is collected for.
const NEUTRAL: Dialect = Dialect {
    blocks: &[],
    functions: &[],
    classes: &[],
    supertypes: |_, _| Vec::new(),
    declare: |_, _, _| {},
    type_name: |_, _| None,
    item: |_, _| None,
    shape: |_, _| None,
    created: None,
    implicit_this: false,
    member_types: false,
    member_aliases: false,
    globals: false,
    only_values: false,
    makers: false,
};

/// That of the languages read without a syntax tree, whose parser tells what
/// each name is: Groovy.
const LEXICAL: Dialect = Dialect {
    implicit_this: true,
    member_types: true,
    ..NEUTRAL
};

/// What a value is, as far as its file tells.
#[derive(Debug)]
struct Value {
    text: String,
    /// Whether that is its type, and no expression.
    is_type: bool,
}

impl Value {
    /// What `path`, the last name first, reads from `root`.
    fn read(root: &str, path: &[String]) -> Self {
        let mut text = root.to_string();
        for read in path.iter().rev().take(MAX_PATH_SEGMENTS) {
            text = format!("{text}.{read}");
        }
        Self {
            text,
            is_type: false,
        }
    }
}

/// Where a node is: the bytes in which what it declares is visible.
#[derive(Debug, Clone)]
struct Place {
    block: Range<usize>,
    function: Range<usize>,
    class: Option<Range<usize>>,
}

/// The block a declaration being one itself (a function) is declared in: the
/// innermost of `kinds` around `node`, or the file.
fn block_around(node: Node<'_>, kinds: &[&str]) -> Range<usize> {
    let mut current = node.parent();
    while let Some(parent) = current {
        if kinds.contains(&parent.kind()) {
            return parent.byte_range();
        }
        current = parent.parent();
    }
    FILE
}

/// The types a file tells of its names. See the module.
pub(crate) struct DeclaredTypes {
    dialect: &'static Dialect,
    /// The variables and parameters, and the members visible by their name.
    names: Declarations,
    /// The members `this.name` denotes, in the class declaring them.
    members: Declarations,
    /// The type of what a call to a function returns.
    functions: Declarations,
    /// Those `this.name()` calls.
    methods: Declarations,
    /// The type parameters and the aliases, with the type they stand for.
    type_names: Declarations,
    /// The names of `names` that are no variable: the functions and classes of
    /// a block, and what is imported there.
    items: Declarations,
    /// The members the rest of the body of a class sees by their names alone,
    /// its functions aside: its variables in Python.
    of_bodies: Declarations,
    /// What the file knows by another name for a function importing it:
    /// `open`, with `open$app$db$open`.
    imports: Declarations,
    classes: Declarations,
    bodies: Declarations,
    named_classes: Classes,
    /// The objects a name is given, by the byte each is written at.
    objects: HashMap<usize, Object>,
    /// The functions defined outside the class declaring them, by their
    /// bytes, each with those of the class ([`Outside`]).
    homes: Vec<(Range<usize>, Range<usize>)>,
    outside: Vec<Outside>,
    /// The namespaces of the file, by their first byte, with their last one
    /// and those around them: `eng::motors`.
    namespaces: HashMap<usize, (usize, String)>,
    /// What each is named by: `eng::motors` and `motors`.
    namespace_names: HashSet<String>,
}

/// A function defined outside the class declaring it, as C++ does:
/// `Repo *Pool::open() { … }`.
#[derive(Debug)]
struct Outside {
    definition: Range<usize>,
    /// The class, as the definition names it, and the bytes naming it. A class
    /// the file does not declare is what the first of its functions there
    /// names.
    class: String,
    named_at: Range<usize>,
    function: String,
    returned: Told,
}

impl Default for DeclaredTypes {
    fn default() -> Self {
        Self::with(&NEUTRAL)
    }
}

/// What the type of a function is recorded as: the table, its name and the
/// bytes it is visible in.
type Returning = (Table, String, Range<usize>);

/// The walk filling a [`DeclaredTypes`].
struct Collector<'s> {
    source: &'s [u8],
    types: DeclaredTypes,
    /// The functions around the node read, the innermost one last, by their
    /// bytes: those whose type is not written are of that of what they return.
    around: Vec<(Range<usize>, Option<Returning>)>,
    /// A function declared before its node is read (`const f = () => …`).
    declared: Option<(Range<usize>, Returning)>,
}

impl Collector<'_> {
    fn walk(&mut self, node: Node<'_>, place: &Place) {
        let dialect = self.types.dialect;
        let kind = node.kind();
        let within = |kinds: &[&str], around: &Range<usize>| {
            if kinds.contains(&kind) {
                node.byte_range()
            } else {
                around.clone()
            }
        };
        let class = if dialect.classes.contains(&kind) {
            let range = node.byte_range();
            // The members of a class are visible in its body for some.
            let declaration = if kind.ends_with("_body") || is_named_type(node) {
                node.parent()
            } else {
                Some(node)
            };
            let name = declaration.and_then(|class| class.child_by_field_name("name"));
            let name = name.map(|name| self.text(name));
            let name = name.or_else(|| Some(container(node, self.source)?.class));
            let supertypes = declaration.map(|class| (dialect.supertypes)(class, self.source));
            let supertypes = supertypes.unwrap_or_default().into_iter();
            let supertypes = supertypes.map(|name| self.types.known_by(name, node.start_byte()));
            let supertypes = supertypes.collect();
            self.types.add_class(name, supertypes, range.clone());
            Some(range)
        } else {
            place.class.clone()
        };
        let place = Place {
            block: within(dialect.blocks, &place.block),
            function: within(dialect.functions, &place.function),
            class,
        };
        (dialect.declare)(node, &place, self);
        if dialect.functions.contains(&kind) {
            let bytes = node.byte_range();
            let declared = self.declared.take_if(|(function, _)| *function == bytes);
            let returning = declared.map(|(_, returning)| returning);
            let bodies = &mut self.types.bodies;
            bodies.add(ANY_FUNCTION, Told::Nothing, bytes.clone());
            self.around.push((bytes, returning));
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.walk(child, &place);
        }
    }

    fn text(&self, node: Node<'_>) -> String {
        node_text(node, self.source)
    }

    fn type_name(&self, type_node: Node<'_>) -> Option<String> {
        let name = (self.types.dialect.type_name)(type_node, self.source)?;
        Some(self.types.known_by(name, type_node.start_byte()))
    }

    /// What a type written beside a name tells of it.
    fn written(&self, type_node: Node<'_>) -> Told {
        Told::written(self.type_with_items(type_node))
    }

    /// What the value a name is given shows of its type.
    fn shown(&self, value: Node<'_>) -> Told {
        let mut value = value;
        loop {
            let copied = |table: Table, name: String| {
                let at = value.start_byte();
                Told::Copied(Read { table, name, at })
            };
            return match shape_of(self.types.dialect, value, self.source) {
                Shape::Same(inner) => {
                    value = inner;
                    continue;
                }
                Shape::Of(type_node) => Told::shown(self.type_with_items(type_node)),
                Shape::Literal => Told::Shown(BUILTIN_RECEIVER.to_string()),
                Shape::Container if self.types.dialect.makers && value.kind() == "object" => {
                    Told::Object(value.start_byte())
                }
                Shape::Container => Told::Shown(CONTAINER.to_string()),
                Shape::Null => Told::Nothing,
                Shape::This => copied(Table::Names, THIS.to_string()),
                Shape::Name(name) => copied(Table::Names, name),
                Shape::Member(object, name) if self.types.is_this(object, self.source) => {
                    copied(Table::Members, self.text(name))
                }
                Shape::Call(None, name) => copied(Table::Functions, self.text(name)),
                Shape::Call(Some(object), name) if self.types.is_this(object, self.source) => {
                    copied(Table::Methods, self.text(name))
                }
                Shape::Call(Some(object), name) => {
                    let dialect = self.types.dialect;
                    match created_by_path(dialect, object, name, self.source) {
                        Some(created) => {
                            Told::Shown(self.types.known_by(created, value.start_byte()))
                        }
                        None => self.read_from(value).map_or(Told::Unknown, Told::Made),
                    }
                }
                Shape::Message(object, selector) if self.types.is_this(object, self.source) => {
                    copied(Table::Methods, selector)
                }
                Shape::Member(..) | Shape::Item(_) | Shape::Message(..) => {
                    self.read_from(value).map_or(Told::Unknown, Told::Made)
                }
                _ => Told::Unknown,
            };
        }
    }

    /// A type written if there is one, else what the value shows.
    fn told(&self, type_node: Option<Node<'_>>, value: Option<Node<'_>>) -> Told {
        let written = type_node.map(|type_node| self.written(type_node));
        match (written, value) {
            (Some(Told::Unknown) | None, Some(value)) => self.shown(value),
            (Some(told), _) => told,
            (None, None) => Told::Unknown,
        }
    }

    fn variable(&mut self, name: Node<'_>, told: Told, scope: &Range<usize>) {
        self.types.add_variable(self.text(name), told, scope);
    }

    /// A function, a class or something imported, by its name.
    fn item(&mut self, name: Node<'_>, scope: &Range<usize>) {
        self.variable(name, Told::Nothing, scope);
        let name = self.text(name);
        self.types.items.add(name, Told::Nothing, scope.clone());
    }

    /// Every name a pattern (`{ a, b: [c] }`) gives a part of a value.
    fn pattern(&mut self, pattern: Node<'_>, names: &[&str], scope: &Range<usize>) {
        if names.contains(&pattern.kind()) {
            self.variable(pattern, Told::Unknown, scope);
        }
        let mut cursor = pattern.walk();
        for child in pattern.named_children(&mut cursor) {
            self.pattern(child, names, scope);
        }
    }

    fn member(&mut self, name: Node<'_>, told: Told, class: &Range<usize>) {
        self.types.add_member(self.text(name), told, class);
    }

    /// A function, whose call returns `returned`: a method of `place`'s class
    /// or a function visible in its block.
    fn function(&mut self, name: Node<'_>, returned: Told, place: &Place, is_method: bool) {
        let name = self.text(name);
        match place.class.as_ref().filter(|_| is_method) {
            Some(class) => self.types.add_method(name, returned, class),
            None => self.types.add_function(name, returned, &place.block),
        }
    }

    /// The function `node` is, of the type `written`, or else of that of what
    /// it returns.
    fn returning(&mut self, node: Node<'_>, written: Option<Node<'_>>, returning: Returning) {
        let told = match (written, node.child_by_field_name("body")) {
            (Some(written), _) => self.written(written),
            // `() => new Repo()`
            (None, Some(value)) if node.kind() == "arrow_function" && !is_block(value) => {
                self.shown(value)
            }
            (None, _) => {
                self.declared = Some((node.byte_range(), returning.clone()));
                Told::Nothing
            }
        };
        self.types.add_returning(returning, told);
    }

    /// `return value`, in the function around it.
    fn returned(&mut self, value: Node<'_>) {
        let at = value.start_byte();
        while self.around.last().is_some_and(|(bytes, _)| bytes.end <= at) {
            self.around.pop();
        }
        if let Some((_, Some(returning))) = self.around.last() {
            let returning = returning.clone();
            let told = self.shown(value);
            self.types.add_returning(returning, told);
        }
    }

    /// A type parameter or an alias, `None` standing for any type.
    fn type_alias(&mut self, name: Node<'_>, stands_for: Option<String>, scope: &Range<usize>) {
        let name = self.text(name);
        if stands_for.as_ref() != Some(&name) {
            let told = Told::written(stands_for);
            self.types.type_names.add(name, told, scope.clone());
        }
    }
}

impl DeclaredTypes {
    fn with(dialect: &'static Dialect) -> Self {
        Self {
            dialect,
            names: Declarations::default(),
            members: Declarations::default(),
            functions: Declarations::default(),
            methods: Declarations::default(),
            type_names: Declarations::default(),
            items: Declarations::default(),
            of_bodies: Declarations::default(),
            imports: Declarations::default(),
            classes: Declarations::default(),
            bodies: Declarations::default(),
            named_classes: Classes::default(),
            objects: HashMap::new(),
            homes: Vec::new(),
            outside: Vec::new(),
            namespaces: HashMap::new(),
            namespace_names: HashSet::new(),
        }
    }

    /// The types the file with the tree `root` tells of its names.
    pub(crate) fn of(lang_name: &str, root: Node<'_>, source: &[u8]) -> Self {
        let dialect = match lang_name {
            "java" => &java::DIALECT,
            "csharp" => &csharp::DIALECT,
            "kotlin" => &kotlin::DIALECT,
            "javascript" | "typescript" => &javascript::DIALECT,
            "python" => &python::DIALECT,
            "c" | "cpp" | "objc" | "objcpp" => &cpp::DIALECT,
            _ => return Self::default(),
        };
        let mut collector = Collector {
            source,
            types: Self::with(dialect),
            around: Vec::new(),
            declared: None,
        };
        if is_objc(lang_name) {
            cpp::add_parts(root, &mut collector);
        }
        if lang_name == "python" {
            let imports = &mut collector.types.imports;
            for import in imports_of_functions(root, source) {
                imports.add(import.name, Told::Written(import.known_by), import.bytes);
            }
            // A type written before the import is read may name what it brings.
            imports.index();
        }
        let place = Place {
            block: FILE,
            function: FILE,
            class: None,
        };
        collector.walk(root, &place);
        collector.types.indexed()
    }

    /// Those of a file read without a syntax tree, to be told one by one.
    pub(crate) fn lexical() -> Self {
        Self::with(&LEXICAL)
    }

    pub(crate) fn add_variable(&mut self, name: String, told: Told, scope: &Range<usize>) {
        self.names.add(name, told, scope.clone());
    }

    pub(crate) fn add_member(&mut self, name: String, told: Told, class: &Range<usize>) {
        for part in self.named_classes.other_parts(class) {
            self.names.add(name.clone(), told.clone(), part.clone());
            self.members.add(name.clone(), told.clone(), part);
        }
        if self.dialect.implicit_this {
            self.names.add(name.clone(), told.clone(), class.clone());
        }
        self.members.add(name, told, class.clone());
    }

    pub(crate) fn add_function(&mut self, name: String, returned: Told, scope: &Range<usize>) {
        self.functions.add(name, returned, scope.clone());
    }

    pub(crate) fn add_method(&mut self, name: String, returned: Told, class: &Range<usize>) {
        for part in self.named_classes.other_parts(class) {
            self.methods.add(name.clone(), returned.clone(), part);
        }
        if self.dialect.implicit_this {
            let functions = &mut self.functions;
            functions.add(name.clone(), returned.clone(), class.clone());
        }
        self.methods.add(name, returned, class.clone());
    }

    fn add_returning(&mut self, (table, name, scope): Returning, told: Told) {
        let declarations = match table {
            Table::Names => &mut self.names,
            Table::Members => &mut self.members,
            Table::Functions => &mut self.functions,
            Table::Methods => &mut self.methods,
        };
        declarations.add(name, told, scope);
    }

    /// The logger the annotations of a class with the body `class` give it: a
    /// value of a library, and none of a class `Log` of the repository.
    pub(crate) fn add_logger<'a>(
        &mut self,
        annotations: impl IntoIterator<Item = &'a str>,
        class: &Range<usize>,
    ) {
        let is_logged = annotations.into_iter().any(|annotation| {
            let name = annotation.rsplit('.').next().unwrap_or(annotation);
            LOGGING_ANNOTATIONS.contains(&name)
        });
        if is_logged {
            let told = Told::Shown(BUILTIN_RECEIVER.to_string());
            self.add_member("log".to_string(), told, class);
        }
    }

    /// A type parameter visible in `scope`, with the type it is bound to.
    pub(crate) fn add_type_parameter(
        &mut self,
        name: String,
        bound: Option<String>,
        scope: &Range<usize>,
    ) {
        let told = Told::written(bound);
        self.type_names.add(name, told, scope.clone());
    }

    /// A class extending `supertypes`, `None` for one without a name.
    pub(crate) fn add_class(
        &mut self,
        name: Option<String>,
        supertypes: Vec<String>,
        body: Range<usize>,
    ) {
        self.classes.add(ANY_CLASS, Told::Nothing, body.clone());
        self.named_classes.add(name, supertypes, body);
    }

    /// The namespace of these `bytes`, by its path.
    fn add_namespace(&mut self, bytes: &Range<usize>, path: String) {
        let around = path
            .match_indices("::")
            .map(|(end, _)| path[end + 2..].to_string());
        self.namespace_names.extend(around);
        self.namespace_names.insert(path.clone());
        self.namespaces.insert(bytes.start, (bytes.end, path));
    }

    /// The body of the class of an object made from `types`, which has no name:
    /// `new Thread() { … }`, `object : Table("t"), Audited { … }`.
    pub(crate) fn add_object(&mut self, types: &[String], body: Range<usize>) {
        if !types.is_empty() {
            let told = Told::Written(types.join(","));
            self.classes.add(OBJECT, told, body);
        }
    }

    /// Makes what was added readable. Each of `assigned` is what a value
    /// given at a byte to a declared name tells of it: `repo = new Repo()`.
    pub(crate) fn with_assigned(mut self, assigned: Vec<(String, Told, usize)>) -> Self {
        let scopes = |declarations: &Declarations| {
            let mut declarations = declarations.clone();
            declarations.index();
            let scope_of =
                |(name, _, at): &(String, Told, usize)| declarations.scope_at(name, *at).cloned();
            assigned.iter().map(scope_of).collect::<Vec<_>>()
        };
        let (names, members) = (scopes(&self.names), scopes(&self.members));
        for (((name, told, _), scope), class) in assigned.into_iter().zip(names).zip(members) {
            match (scope, class) {
                (Some(scope), Some(class)) if scope == class => {
                    self.add_member(name, told, &class);
                }
                (Some(scope), _) => self.add_variable(name, told, &scope),
                (None, _) => {}
            }
        }
        self.indexed()
    }

    fn indexed(mut self) -> Self {
        self.named_classes.index();
        self.home_functions();
        for declarations in [
            &mut self.names,
            &mut self.members,
            &mut self.functions,
            &mut self.methods,
            &mut self.type_names,
            &mut self.items,
            &mut self.of_bodies,
            &mut self.classes,
            &mut self.bodies,
        ] {
            declarations.index();
        }
        self
    }

    /// Makes each function defined outside its class a method of it.
    fn home_functions(&mut self) {
        let mut undeclared: HashMap<String, Range<usize>> = HashMap::new();
        for outside in std::mem::take(&mut self.outside) {
            let declared = self.class_named(&outside.class, outside.definition.start);
            let class = declared.cloned().unwrap_or_else(|| {
                let named_at = undeclared.entry(outside.class).or_insert(outside.named_at);
                named_at.clone()
            });
            self.add_method(outside.function, outside.returned, &class);
            self.homes.push((outside.definition, class));
        }
        for (class, named_at) in undeclared {
            self.named_classes.add(Some(class), Vec::new(), named_at);
        }
        self.named_classes.index();
    }

    /// The function defined outside its class around byte `at`, and that
    /// class.
    fn home_at(&self, at: usize) -> Option<&(Range<usize>, Range<usize>)> {
        let started = self
            .homes
            .partition_point(|(function, _)| function.start <= at);
        let home = &self.homes[started.checked_sub(1)?];
        home.0.contains(&at).then_some(home)
    }

    /// The bytes of the innermost class around byte `at`, or of the one a
    /// function defined there is a method of.
    pub(crate) fn class_at(&self, at: usize) -> Option<&Range<usize>> {
        let around = self.classes.scope_at(ANY_CLASS, at);
        around.or_else(|| self.home_at(at).map(|(_, class)| class))
    }

    /// The bytes of the class `path` names at byte `at`.
    fn class_named(&self, path: &str, at: usize) -> Option<&Range<usize>> {
        let is_visible = self.dialect.member_types;
        self.named_classes
            .find(self.without_namespace(path), at, is_visible)
    }

    /// `path` without the namespaces of the file it starts with: `Repo` for
    /// `eng::Repo`.
    fn without_namespace<'p>(&self, path: &'p str) -> &'p str {
        let mut scopes = path.rmatch_indices("::");
        let scope = scopes.find(|(end, _)| self.namespace_names.contains(&path[..*end]));
        scope.map_or(path, |(end, _)| &path[end + 2..])
    }

    fn declarations(&self, table: Table) -> &Declarations {
        match table {
            Table::Names => &self.names,
            Table::Members => &self.members,
            Table::Functions => &self.functions,
            Table::Methods => &self.methods,
        }
    }

    /// Where the declaration of `name` byte `at` sees is read: there for one
    /// around it, else in the class declaring it as a member, when the one of
    /// that byte is written elsewhere in the file or inherits it. `None` for a
    /// member no class of the file declares.
    fn read_at(
        &self,
        table: Table,
        name: &str,
        at: usize,
    ) -> Option<(usize, Option<&Range<usize>>)> {
        let is_member = matches!(table, Table::Members | Table::Methods);
        let here = (!is_member).then_some((at, None));
        let Some(class) = self.class_at(at) else {
            return here;
        };
        let declarations = self.declarations(table);
        let around = declarations.scope_at(name, at);
        let is_found = around.is_some_and(|scope| {
            // What a function declares comes before the members of its class.
            let function = self.home_at(at).map_or(class, |(function, _)| function);
            scope == class
                || !is_member && function.start <= scope.start && scope.end <= function.end
        });
        if is_found {
            return Some((at, None));
        }
        if !is_member && !self.dialect.implicit_this {
            return here;
        }
        let hierarchy = self
            .named_classes
            .hierarchy(class, self.dialect.member_types);
        // A class the file does not declare is in no hierarchy.
        let classes = if hierarchy.is_empty() {
            vec![class]
        } else {
            hierarchy
        };
        let mut classes = classes.into_iter();
        let declaring =
            classes.find(|class| declarations.scope_at(name, class.start) == Some(*class));
        declaring.map(|class| (class.start, Some(class))).or(here)
    }

    /// The body of the class around byte `at` and the types its object is made
    /// from, when it is that of an object without a name.
    fn object_at(&self, at: usize) -> Option<(&Range<usize>, &str)> {
        let body = self.class_at(at)?;
        match self.classes.at(OBJECT, at) {
            Binding::Typed(types) if self.classes.scope_at(OBJECT, at) == Some(body) => {
                Some((body, types))
            }
            _ => None,
        }
    }

    /// The objects without a name around byte `at`, the innermost first, up to
    /// a class that has one.
    fn objects_around(&self, at: usize) -> impl Iterator<Item = (&Range<usize>, &str)> {
        std::iter::successors(self.object_at(at), |(body, _)| {
            self.object_at(body.start.checked_sub(1)?)
        })
    }

    /// The types the objects without a name are made from that are around byte
    /// `at`, the name of an entity, or in its `bytes`.
    pub(crate) fn object_types(&self, at: usize, bytes: Option<&Range<usize>>) -> ObjectTypes {
        let types = |types: &str| types.split(',').map(str::to_string).collect::<Vec<_>>();
        let around = self.objects_around(at);
        let mut within: Vec<String> = bytes
            .into_iter()
            .flat_map(|bytes| self.classes.told_within(OBJECT, bytes))
            .flat_map(types)
            .collect();
        within.sort_unstable();
        within.dedup();
        ObjectTypes {
            around: around.flat_map(|(_, made_from)| types(made_from)).collect(),
            within,
        }
    }

    /// The receiver a call to `method` made at byte `at` on `receiver` carries.
    /// The class of an object without a name is no entity: what it declares
    /// is found in the class around it, and a call on nothing or on `this` of
    /// a method it does not declare tells the types the object is made from
    /// ([`OBJECT_RECEIVER`]).
    pub(crate) fn of_object(
        &self,
        receiver: Option<String>,
        method: &str,
        at: usize,
    ) -> Option<String> {
        let is_written = receiver.is_some();
        if receiver.as_deref().is_some_and(|receiver| receiver != THIS) {
            return receiver;
        }
        let types: Vec<&str> = self
            .objects_around(at)
            .take(if is_written { 1 } else { usize::MAX })
            .take_while(|(body, _)| self.methods.scope_at(method, body.start) != Some(*body))
            .map(|(_, types)| types)
            .collect();
        if types.is_empty() {
            return receiver;
        }
        let marker = if is_written {
            OBJECT_RECEIVER
        } else {
            IMPLICIT_OBJECT_RECEIVER
        };
        Some(format!("{marker}{}>", types.join(",")))
    }

    /// What a call made on `expression` carries as its receiver: see
    /// [`Self::receiver_of`].
    pub(crate) fn receiver(&self, expression: Node<'_>, source: &[u8]) -> String {
        let (root, path, at) = self.path_to(expression, source);
        self.receiver_of(root, path, at)
    }

    /// What a call made on the value `path` reads from `root`, which starts at
    /// byte `at`, carries as its receiver: `c()`, `b` for `root.b.c()`, the
    /// last one read first. When the type of the value is not told, what it is
    /// read from follows a `=`, by the type of that if the file tells it:
    /// `log=Options.log`.
    pub(crate) fn receiver_of(&self, root: Root, path: Vec<String>, at: usize) -> String {
        let value = Expression { root, path, at };
        let read = self.read_from(&value);
        let Expression { root, mut path, at } = value;
        if let Some(Value { text, is_type }) = &read
            && *is_type
            && text != THIS
        {
            return text.clone();
        }
        // An item is of no type its container tells.
        let item = path.iter().position(|read| read == ITEMS);
        let receiver = match item {
            Some(item) => {
                path.truncate(item);
                self.named_receiver(Root::Unknown, path, at)
            }
            None => self.named_receiver(root, path, at),
        };
        match read {
            Some(read) if unmarked(&receiver) != unmarked(&read.text) => {
                format!("{receiver}={}", read.text)
            }
            _ => receiver,
        }
    }

    /// What `value` is: its type, or what it is read from.
    fn read_from(&self, value: &Expression) -> Option<Value> {
        self.follow(value.clone(), MAX_STEPS * 2)
    }

    fn follow(&self, value: Expression, steps: usize) -> Option<Value> {
        let steps = steps.checked_sub(1)?;
        let Expression { root, mut path, at } = value;
        match root {
            Root::Named(name) => self.follow_name((Table::Names, &name, at), path, steps),
            Root::Called(name) => self.follow_name((Table::Functions, &name, at), path, steps),
            Root::Of(written) => {
                let created = self.type_receiver(&written?, at)?;
                self.members_from(created, path, at)
            }
            Root::This(text) => {
                let extended = self.this(text.clone(), at);
                if extended != text {
                    return self.members_from(extended, path, at);
                }
                let read = path.pop()?;
                let (table, name) = match read.strip_suffix("()") {
                    Some(method) => (Table::Methods, method),
                    None => (Table::Members, read.as_str()),
                };
                self.follow_name((table, name, at), path, steps)
            }
            Root::Super | Root::Literal | Root::Container | Root::Unknown => None,
        }
    }

    /// `path`, at byte `at`, starting with the name the file knows that of
    /// `path` by: another one when a function around imports it.
    fn known_by(&self, path: String, at: usize) -> String {
        self.imported(&path, &(at..at + 1)).unwrap_or(path)
    }

    /// The same for a `path` in some of `bytes`, `None` when no function
    /// around imports what it starts with, or when it is something else there:
    /// a parameter of a function in it, or a value of a type the file tells.
    pub(crate) fn imported(&self, path: &str, bytes: &Range<usize>) -> Option<String> {
        let (name, members) = path.split_at(path.find('.').unwrap_or(path.len()));
        let (Binding::Typed(known_by), function) = self.imports.within(name, bytes)? else {
            return None;
        };
        let is_in =
            |scope: &Range<usize>| function.start <= scope.start && scope.end <= function.end;
        let is_hidden = self.names.within(name, bytes).is_some_and(|(told, scope)| {
            is_in(scope) && (scope != function || matches!(told, Binding::Typed(_)))
        });
        let is_replaced = self.functions.within(name, bytes);
        let is_replaced = is_replaced.is_some_and(|(_, scope)| is_in(scope));
        (!is_hidden && !is_replaced).then(|| format!("{known_by}{members}"))
    }

    /// The same for the value `name` has at byte `at`, when it is read from
    /// nothing else: `except ImportError: open = other`.
    fn imported_value(&self, name: &str, at: usize) -> Option<String> {
        let read = self.names.at(name, at);
        let is_given = matches!(read, Binding::Copied(_) | Binding::Made(_));
        self.imported(name, &(at..at + 1)).filter(|_| !is_given)
    }

    /// What `path` reads from the value `name` of `table` at byte `at`.
    fn follow_name(
        &self,
        (table, name, at): (Table, &str, usize),
        mut path: Vec<String>,
        steps: usize,
    ) -> Option<Value> {
        // `const that = this`, or `super().open()` in Python.
        if name == THIS || (name == "super" && table == Table::Functions) {
            return self.typed(table, name, &mut path, at).and_then(|own| {
                let is_own = own == THIS && !path.is_empty();
                is_own.then(|| Value::read(THIS, &path))
            });
        }
        if matches!(table, Table::Names | Table::Functions)
            && let Some(known_by) = self.imported_value(name, at)
        {
            return self.follow_name((table, &known_by, at), path, steps);
        }
        let is_known = |told: &String| !matches!(told.as_str(), CONTAINER | UNKNOWN_RECEIVER);
        if let Some(told) = self.typed(table, name, &mut path, at).filter(is_known) {
            return self.members_from(told, path, at);
        }
        let text = |root: &str, path: &[String]| Some(Value::read(root, path));
        let own = match table {
            Table::Names => name.to_string(),
            Table::Functions => format!("{name}()"),
            Table::Members => format!("{THIS}.{name}"),
            Table::Methods => format!("{THIS}.{name}()"),
        };
        // What a variable holds is called: its name is of no function.
        if table == Table::Functions
            && self.functions.scope_at(name, at).is_none()
            && self.is_local_value(name, at)
        {
            return None;
        }
        let Some((read_at, _)) = self.read_at(table, name, at) else {
            return text(&own, &path);
        };
        let is_function = table == Table::Functions;
        match self.declarations(table).at(name, read_at) {
            Binding::Copied(from) => {
                let made = if from.table == Table::Functions || !is_function {
                    None
                } else {
                    text(&own, &path)
                };
                self.follow_name(
                    (from.table, &from.name, from.at),
                    path,
                    steps.checked_sub(1)?,
                )
                .or(made)
            }
            // What the file declares or imports, which others may too.
            Binding::Made(_) | Binding::Untyped
                if table == Table::Names
                    && self.dialect.globals
                    && !path.is_empty()
                    && self.names.scope_at(name, read_at) == Some(&FILE) =>
            {
                text(&own, &path)
            }
            Binding::Made(made) => {
                path.extend(made.path.iter().cloned());
                let made = Expression {
                    root: made.root.clone(),
                    path,
                    at: made.at,
                };
                self.follow(made, steps)
            }
            Binding::Object(object) if !is_function => {
                let is_read = path.iter().all(|name| !name.ends_with(')'));
                let (first, last) = self.objects.get(&object)?.lines;
                if is_read {
                    // Two objects may be on one line: a name others see tells
                    // which one it is.
                    let is_seen = table == Table::Members
                        || self.names.scope_at(name, read_at) == Some(&FILE);
                    let named = is_seen.then(|| Value::read(&own, &path).text);
                    let named = named.unwrap_or_default();
                    text(&format!("{{{first}-{last}}}{named}"), &[])
                } else {
                    text(&own, &path)
                }
            }
            _ if is_function => text(&own, &path),
            Binding::Unbound if table == Table::Names => {
                if self.dialect.globals {
                    text(&own, &path).filter(|_| !path.is_empty())
                } else {
                    // One its class inherits from one of another file, or one
                    // of a file of Kotlin.
                    let may_be_member = self.dialect.implicit_this
                        && (self.class_at(at).is_some() || self.dialect.created.is_some())
                        && !is_capitalized(name)
                        && !name.contains([':', '.']);
                    let member = may_be_member.then(|| format!("{THIS}.{name}"))?;
                    text(&member, &path)
                }
            }
            _ => None,
        }
    }

    /// The type of the value `name` of `table`, or of an item of it that
    /// `path` reads, which is then taken from it.
    fn typed(&self, table: Table, name: &str, path: &mut Vec<String>, at: usize) -> Option<String> {
        self.typed_item(path, |items| {
            self.type_of(table, &format!("{name}{items}"), at)
        })
    }

    /// The type `of` gives what the first names of `path` read: the value
    /// itself, its items (`[]`), or those of its items.
    fn typed_item(
        &self,
        path: &mut Vec<String>,
        of: impl Fn(&str) -> Option<String>,
    ) -> Option<String> {
        let mut told = of("")?;
        let mut items = String::new();
        let mut left = path.len();
        while let Some(read) = left.checked_sub(1).map(|last| path[last].as_str()) {
            let Some(gives) = given_by(read) else {
                break;
            };
            let Some(item) = of(&format!("{items}{ITEMS}")) else {
                break;
            };
            left -= 1;
            if gives == Gives::One {
                items.push_str(ITEMS);
                told = item;
                path.truncate(left);
            }
        }
        Some(told)
    }

    /// What `path` reads from a value of the type `told`.
    fn members_from(&self, told: String, mut path: Vec<String>, at: usize) -> Option<Value> {
        let mut told = told;
        while let Some(read) = path.pop() {
            let member = self.typed_item(&mut path, |items| {
                self.type_of_member(&told, &format!("{read}{items}"), at)
            });
            match member {
                Some(member) if !self.is_object(&told, &read, at) => told = member,
                _ => {
                    path.push(read);
                    break;
                }
            }
        }
        if path.is_empty() {
            let is_type = told != CONTAINER;
            return is_type.then_some(Value {
                text: told,
                is_type,
            });
        }
        let is_known = ![BUILTIN_RECEIVER, CONTAINER, UNKNOWN_RECEIVER].contains(&told.as_str());
        is_known.then(|| Value::read(&told, &path))
    }

    /// Whether the member `name` of the type `class`, as byte `at` names it, is
    /// an object the class writes: `store = { open() {} }`.
    fn is_object(&self, class: &str, name: &str, at: usize) -> bool {
        let class = self.class_named(class, at).filter(|_| self.dialect.makers);
        let read = class.and_then(|class| self.read_at(Table::Members, name, class.start));
        read.is_some_and(|(at, _)| matches!(self.members.at(name, at), Binding::Object(_)))
    }

    /// The functions of the file returning what another of its functions
    /// does, each with that one: `open` with `make` for
    /// `const open = () => make()`.
    pub(crate) fn wrappers(&self) -> Vec<(String, String)> {
        let is_of_file = |name: &str| self.functions.scope_at(name, FILE.start) == Some(&FILE);
        let mut wrappers: Vec<(String, String)> = self
            .functions
            .names()
            .filter(|name| is_of_file(name))
            .filter_map(|name| match self.functions.at(name, FILE.start) {
                Binding::Copied(from) if from.table == Table::Functions => {
                    let scope = self.functions.scope_at(&from.name, from.at);
                    (scope == Some(&FILE)).then(|| (name.to_string(), from.name.clone()))
                }
                _ => None,
            })
            .collect();
        wrappers.sort();
        wrappers
    }

    /// What the member `name` of the object `value` is written as is the name
    /// of: `halt` for `stop` in `const api = { stop: halt }`.
    pub(crate) fn given_in_object(
        &self,
        value: Node<'_>,
        name: &str,
        source: &[u8],
    ) -> Option<&str> {
        let (Root::Named(object), path, at) = self.path_to(value, source) else {
            return None;
        };
        let at = self.read_at(Table::Names, &object, at)?.0;
        match self.names.at(&object, at) {
            Binding::Object(at) if path.is_empty() => {
                self.objects.get(&at)?.given.get(name).map(String::as_str)
            }
            _ => None,
        }
    }

    /// The name of the part of a value the variable `name` of a function is at
    /// byte `at`, and the call giving that value: `const { copy } = useCopy()`.
    pub(crate) fn part_of_result(&self, name: &str, at: usize) -> Option<(&str, String)> {
        let Binding::Made(made) = self.names.at(name, at) else {
            return None;
        };
        let (part, maker) = made.path.split_first()?;
        let is_part = part != ITEMS && !part.ends_with(')');
        let is_call = match maker.first() {
            Some(read) => read.ends_with(')'),
            None => matches!(made.root, Root::Called(_)),
        };
        if !is_part || !is_call || !self.is_local_value(name, at) {
            return None;
        }
        let maker = Expression {
            root: made.root.clone(),
            path: maker.to_vec(),
            at: made.at,
        };
        Some((part, self.read_from(&maker)?.text))
    }

    /// What the path to `expression` starts with and the byte that is at, and
    /// the names read from it, the last one first.
    fn path_to(&self, expression: Node<'_>, source: &[u8]) -> (Root, Vec<String>, usize) {
        let mut path: Vec<String> = Vec::new();
        let mut current = expression;
        let root = loop {
            match shape_of(self.dialect, current, source) {
                Shape::Same(inner) => current = inner,
                Shape::Name(name) if self.is_of_body(&name, current.start_byte()) => {
                    path.push(name);
                    break Root::This("self".to_string());
                }
                Shape::Name(name) => break Root::Named(name),
                // Written `self` in Objective-C.
                Shape::This if current.kind() == THIS => break Root::This(THIS.to_string()),
                Shape::This => break Root::This(node_text(current, source)),
                Shape::Super => break Root::Super,
                Shape::Of(type_node) => {
                    break Root::Of((self.dialect.type_name)(type_node, source));
                }
                Shape::OfInner(outer, inner) => {
                    break Root::Of(self.inner_type(outer, inner, source));
                }
                Shape::Member(object, name) => {
                    path.push(node_text(name, source));
                    current = object;
                }
                Shape::Call(None, name) => break Root::Called(node_text(name, source)),
                Shape::Call(Some(object), name) => {
                    if let Some(created) = created_by_path(self.dialect, object, name, source) {
                        let created = self.known_by(created, current.start_byte());
                        break Root::Of(Some(created));
                    }
                    path.push(node_text(name, source) + "()");
                    current = object;
                }
                Shape::Message(object, selector) => {
                    path.push(selector + "()");
                    current = object;
                }
                Shape::Literal => break Root::Literal,
                Shape::Container => break Root::Container,
                Shape::Item(container) => {
                    path.push(ITEMS.to_string());
                    current = container;
                }
                Shape::Null | Shape::Other => break Root::Unknown,
            }
        };
        (root, path, current.start_byte())
    }

    /// The value `path` reads from `root`, by the type of `root` or by its
    /// name.
    fn named_receiver(&self, root: Root, mut path: Vec<String>, at: usize) -> String {
        let unknown = || UNKNOWN_RECEIVER.to_string();
        let mut root = match root {
            Root::Named(name) => self.named(name, at),
            Root::This(text) => match path.last().and_then(|name| self.type_of_own(name, at)) {
                Some(told) => {
                    path.pop();
                    told
                }
                None => self.this(text, at),
            },
            Root::Super => "super".to_string(),
            Root::Called(name) => self.called(name, at),
            Root::Of(name) => name
                .and_then(|name| self.type_receiver(&name, at))
                .unwrap_or_else(unknown),
            Root::Literal => BUILTIN_RECEIVER.to_string(),
            Root::Container => CONTAINER.to_string(),
            Root::Unknown => unknown(),
        };
        while let Some(told) = path
            .last()
            .and_then(|name| self.type_of_member(&root, name, at))
        {
            root = told;
            path.pop();
        }
        if path.is_empty() {
            return if root == CONTAINER {
                BUILTIN_RECEIVER.to_string()
            } else {
                root
            };
        }
        if root == CONTAINER || root.starts_with("super") {
            root = unknown();
        }
        path.truncate(MAX_PATH_SEGMENTS);
        path.push(root);
        path.reverse();
        path.join(".")
    }

    /// The type `outer.new Inner()` creates an object of, as far as the file
    /// tells that of `outer`.
    pub(crate) fn inner_type(
        &self,
        outer: Node<'_>,
        inner: Node<'_>,
        source: &[u8],
    ) -> Option<String> {
        let inner = (self.dialect.type_name)(inner, source)?;
        let outer = self.receiver(outer, source);
        let outer = outer.split_once('=').map_or(&*outer, |(outer, _)| outer);
        if outer == THIS {
            return Some(inner);
        }
        let path = outer.trim_matches(['<', '>']);
        let is_type = !path.contains('(') && path.rsplit('.').next().is_some_and(is_capitalized);
        is_type.then(|| match outer.strip_suffix('>') {
            Some(marked) => format!("{marked}.{inner}>"),
            None => format!("{outer}.{inner}"),
        })
    }

    /// The type of the member `name` (`size`, `open()`) read from `this`.
    fn type_of_own(&self, name: &str, at: usize) -> Option<String> {
        let (read, items) = split_items(name);
        match read.strip_suffix("()") {
            Some(method) => self.type_of(Table::Methods, &format!("{method}{items}"), at),
            None => self.type_of(Table::Members, name, at),
        }
    }

    /// The type of the member `name` (`size`, `open()`) of a value of the type
    /// `class`, as byte `at` names it, when the file declares both.
    fn type_of_member(&self, class: &str, name: &str, at: usize) -> Option<String> {
        if class == THIS {
            return self.type_of_own(name, at);
        }
        let body = self.class_named(class.trim_matches(['<', '>']), at)?;
        let told = self.type_of_own(name, body.start)?;
        Some(if told == THIS {
            class.to_string()
        } else {
            told
        })
    }

    /// What the type written `path` on the line of the bytes `line` is: a type
    /// parameter is no class of its name, and an alias is the type it stands
    /// for. `is_declared` tells whether the file declares a name in some bytes:
    /// one declared there too is what it says.
    pub(crate) fn stands_for(
        &self,
        path: &str,
        line: &Range<usize>,
        is_declared: impl Fn(&str, &Range<usize>) -> bool,
    ) -> StandsFor {
        if let Some(known_by) = self.imported(path, line) {
            return StandsFor::Type(known_by);
        }
        let mut found = StandsFor::Itself;
        let mut path = path.to_string();
        // An alias may stand for another; two may stand for each other.
        for _ in 0..MAX_STEPS {
            let Some(alias) = self.alias(&path, line) else {
                return found;
            };
            let Alias {
                name,
                told,
                scope,
                members,
            } = alias;
            if is_declared(name, scope) {
                return found;
            }
            let target = match told {
                Binding::Typed(target) if ![BUILTIN_RECEIVER, CONTAINER].contains(&target) => {
                    target.strip_prefix(POINTS_TO).unwrap_or(target)
                }
                _ => return StandsFor::Nothing,
            };
            let target = target.trim_matches(['<', '>']);
            let is_named = target.starts_with(|c: char| c.is_alphabetic() || c == '_');
            // `type Clock = ReturnType<typeof makeClock>`
            if !is_named || target.ends_with(')') {
                return StandsFor::Nothing;
            }
            path = format!("{target}{members}");
            found = StandsFor::Type(path.clone());
        }
        found
    }

    /// The alias or the type parameter the type `path` starts with, as some of
    /// `bytes` name it.
    fn alias<'p>(&self, path: &'p str, bytes: &Range<usize>) -> Option<Alias<'p, '_>> {
        let end = path.find(['.', ':']).unwrap_or(path.len());
        let (name, members) = path.split_at(end);
        let found = self.type_names.within(name, bytes);
        if !self.dialect.member_aliases {
            return found.map(|(told, scope)| Alias {
                name,
                told,
                scope,
                members,
            });
        }
        let found = found.or_else(|| self.inherited_alias(name, bytes.start));
        if let Some((told, scope)) = found {
            return Some(Alias {
                name,
                told,
                scope,
                members,
            });
        }
        // `Repo::Ptr`, `eng::Motors::iterator`
        let ends = path
            .match_indices("::")
            .map(|(end, _)| end)
            .chain([path.len()]);
        let mut names = ends.clone().zip(ends.skip(1));
        names.find_map(|(scope_end, end)| {
            let name = &path[scope_end + 2..end];
            let (told, scope) = self.alias_in(&path[..scope_end], name, bytes.start)?;
            let members = &path[end..];
            Some(Alias {
                name,
                told,
                scope,
                members,
            })
        })
    }

    /// The alias `name` that the class around byte `at`, defined elsewhere in
    /// the file, declares or inherits.
    fn inherited_alias(&self, name: &str, at: usize) -> Option<(Binding<'_>, &Range<usize>)> {
        let class = self.class_at(at)?;
        let mut classes = self.named_classes.hierarchy(class, false).into_iter();
        classes.find_map(|class| {
            let (told, scope) = self
                .type_names
                .within(name, &(class.start..class.start + 1))?;
            (scope == class).then_some((told, scope))
        })
    }

    /// The alias `name` of the class or of the namespace byte `at` names by
    /// the path `scope`.
    fn alias_in(&self, scope: &str, name: &str, at: usize) -> Option<(Binding<'_>, &Range<usize>)> {
        let class = self.class_named(scope, at);
        let is_named = |bytes: &Range<usize>| {
            let namespace = self.namespaces.get(&bytes.start);
            class == Some(bytes)
                || namespace.is_some_and(|(_, path)| {
                    let around = path.strip_suffix(scope);
                    around.is_some_and(|around| around.is_empty() || around.ends_with("::"))
                })
        };
        self.type_names
            .declared(name)
            .find(|(_, bytes)| is_named(bytes))
    }

    /// Whether `name` is at byte `at` a parameter or a variable of a block, or
    /// a member of a class visible by its name: nothing else declares it.
    pub(crate) fn is_local_value(&self, name: &str, at: usize) -> bool {
        self.variable_scope(name, at)
            .is_some_and(|scope| *scope != FILE)
    }

    /// Whether `name` is at byte `at` that of a variable, one of the file
    /// included, and of no function nor class.
    pub(crate) fn is_variable(&self, name: &str, at: usize) -> bool {
        self.variable_scope(name, at).is_some()
    }

    /// Whether the file declares or imports `name`, for itself or in a
    /// function.
    pub(crate) fn declares(&self, name: &str) -> bool {
        self.names.declared(name).next().is_some()
    }

    /// Whether one of these is a function.
    pub(crate) fn declares_function(&self, name: &str) -> bool {
        self.functions.declared(name).next().is_some()
    }

    /// The names the value of the variable `name`, read at byte `at`, is read
    /// through, and the byte of the first one: `events`, `EventEmitter` for
    /// `const Base = events.EventEmitter`.
    pub(crate) fn read_through(&self, name: &str, at: usize) -> Option<(Vec<&str>, usize)> {
        match self.names.at(name, at) {
            Binding::Copied(from) if from.table == Table::Names => {
                Some((vec![&from.name], from.at))
            }
            Binding::Made(made) => {
                let Root::Named(root) = &made.root else {
                    return None;
                };
                let is_name = |read: &String| read != ITEMS && !read.ends_with(')');
                let path = made.path.iter().rev().map(String::as_str);
                let names = std::iter::once(root.as_str()).chain(path).collect();
                made.path.iter().all(is_name).then_some((names, made.at))
            }
            _ => None,
        }
    }

    /// The scope of the variable `name` read at byte `at`.
    fn variable_scope(&self, name: &str, at: usize) -> Option<&Range<usize>> {
        let at = self
            .read_at(Table::Names, name, at)
            .map_or(at, |(at, _)| at);
        let is_item = |scope: &Range<usize>| {
            let mut tables = [&self.functions, &self.items].into_iter();
            tables.any(|items| items.scope_at(name, at) == Some(scope))
        };
        self.names
            .scope_at(name, at)
            .filter(|scope| !is_item(scope))
    }

    /// Whether `name` is at byte `at` a member the body of the class around it
    /// sees by its name alone.
    fn is_of_body(&self, name: &str, at: usize) -> bool {
        let Some(seen) = self.of_bodies.scope_at(name, at) else {
            return false;
        };
        let function = self.bodies.scope_at(ANY_FUNCTION, at);
        self.class_at(at).is_some_and(|class| {
            class.start < seen.start
                && class.end == seen.end
                && function.is_none_or(|function| function.start < class.start)
        })
    }

    /// Whether byte `at` is in a function.
    pub(crate) fn is_in_function(&self, at: usize) -> bool {
        self.bodies.scope_at(ANY_FUNCTION, at).is_some()
    }

    /// The bytes the function, the class or the constant `name` that starts
    /// at byte `start` is visible in, when a function declares it in its body.
    pub(crate) fn local_scope(&self, name: &str, start: usize) -> Option<&Range<usize>> {
        // It may declare another one of its name.
        let before = start.checked_sub(1)?;
        let mut declared = [&self.items, &self.functions, &self.names].into_iter();
        let scope = declared.find_map(|declared| declared.scope_at(name, before))?;
        let is_member = self.class_at(before) == Some(scope);
        let is_local = *scope != FILE && !is_member && self.is_in_function(scope.start);
        is_local.then_some(scope)
    }

    fn is_this(&self, expression: Node<'_>, source: &[u8]) -> bool {
        matches!(shape_of(self.dialect, expression, source), Shape::This)
    }

    /// `this`, written `text`: the object of the class around it, or the
    /// receiver of the extension function around it.
    fn this(&self, text: String, at: usize) -> String {
        if let Some((_, label)) = text.split_once('@') {
            let is_type = is_capitalized(label);
            return if is_type { label } else { UNKNOWN_RECEIVER }.to_string();
        }
        let in_class = self.classes.scope_at(ANY_CLASS, at);
        let extended = self
            .names
            .scope_at(THIS, at)
            .filter(|function| in_class.is_none_or(|class| class.start <= function.start))
            .map(|_| self.names.at(THIS, at));
        match extended {
            Some(Binding::Typed(name)) => self
                .type_receiver(name, at)
                .unwrap_or_else(|| UNKNOWN_RECEIVER.to_string()),
            Some(_) => UNKNOWN_RECEIVER.to_string(),
            None => text,
        }
    }

    /// The receiver a value named `name` is at byte `at`.
    fn named(&self, name: String, at: usize) -> String {
        if let Some(receiver) = self.type_of(Table::Names, &name, at) {
            return receiver;
        }
        if let Some(known_by) = self.imported(&name, &(at..at + 1)) {
            return known_by;
        }
        // It is not what the imports of the file say of its name.
        let read_at = self.read_at(Table::Names, &name, at);
        if self
            .names
            .hides_file_name(&name, read_at.map_or(at, |(at, _)| at))
        {
            return UNKNOWN_RECEIVER.to_string();
        }
        if self.dialect.only_values && is_capitalized(name.rsplit("::").next().unwrap_or(&name)) {
            // Alone, it would be read as the type of a value.
            return format!("{UNKNOWN_RECEIVER}.{name}");
        }
        let is_global = self.dialect.globals
            && !is_capitalized(&name)
            && self.names.scope_at(&name, at).is_none();
        if is_global { format!("<{name}>") } else { name }
    }

    /// The receiver what `name()` returns is at byte `at`.
    fn called(&self, name: String, at: usize) -> String {
        if let Some(receiver) = self.type_of(Table::Functions, &name, at) {
            return receiver;
        }
        if let Some(known_by) = self.imported(&name, &(at..at + 1)) {
            return known_by + "()";
        }
        let is_declared = [&self.functions, &self.names]
            .iter()
            .any(|declarations| declarations.scope_at(&name, at).is_some());
        if self.dialect.globals && !is_declared && name != "super" {
            format!("<{name}>()")
        } else {
            name + "()"
        }
    }

    /// The receiver a value read from `table` is, when its type is told: that
    /// of the items of a container for `all[]`.
    fn type_of(&self, table: Table, name: &str, at: usize) -> Option<String> {
        let mut class = self.class_at(at);
        let (name, items) = split_items(name);
        let (mut table, mut name, mut at) = (table, name, at);
        for _ in 0..MAX_STEPS {
            if name == THIS {
                // `const that = this` in the class around the call.
                let is_own = self.class_at(at) == class && items.is_empty();
                return is_own.then(|| THIS.to_string());
            }
            if matches!(table, Table::Names | Table::Functions)
                && let Some(known_by) = self.imported_value(name, at)
            {
                // Calling a class creates an object of it.
                let is_created = table == Table::Functions && is_capitalized(name);
                let is_type = is_created && items.is_empty();
                return is_type.then(|| self.type_receiver(&known_by, at))?;
            }
            let (read_at, declaring) = self.read_at(table, name, at)?;
            at = read_at;
            // What a class gives is one of those extending it.
            class = declaring.or(class);
            let declarations = self.declarations(table);
            match declarations.at(name, at) {
                Binding::Typed(declared) if items.is_empty() => {
                    return self.type_receiver(declared, at);
                }
                Binding::Typed(declared) => {
                    let of_items = format!("{name}{items}");
                    let scope = declarations.scope_at(name, at);
                    if declarations.scope_at(&of_items, at) == scope
                        && let Binding::Typed(item) = declarations.at(&of_items, at)
                    {
                        return self.type_receiver(item, at);
                    }
                    // `type Repos = Repo[]`
                    return match self.type_names.at(&format!("{declared}{items}"), at) {
                        Binding::Typed(item) => self.type_receiver(item, at),
                        _ => None,
                    };
                }
                Binding::Copied(from) => (table, name, at) = (from.table, &from.name, from.at),
                Binding::Unbound
                    if table == Table::Functions
                        && self.dialect.created.is_some()
                        && is_capitalized(name)
                        && items.is_empty() =>
                {
                    // `Model = Fast if fast else Slow`
                    let is_value = self.is_local_value(name, at);
                    return (!is_value).then(|| self.type_receiver(name, at))?;
                }
                Binding::Object(_) => return items.is_empty().then(|| CONTAINER.to_string()),
                Binding::Made(_) | Binding::Untyped | Binding::Unbound => return None,
            }
        }
        None
    }

    /// The receiver a value of the type written `name` is: the type an alias
    /// or a type parameter stands for, none when that may be any.
    fn type_receiver(&self, name: &str, at: usize) -> Option<String> {
        if let Some(held) = name.strip_prefix(POINTS_TO) {
            let held = self.type_receiver(held, at)?;
            return Some(format!("{POINTS_TO}{held}"));
        }
        // `- (instancetype)init`
        if name == THIS {
            return Some(name.to_string());
        }
        let mut name = name;
        // An alias may stand for another; two may stand for each other.
        for _ in 0..MAX_STEPS {
            let alias = self.alias(name, &(at..at + 1));
            match alias.filter(|alias| alias.members.is_empty()) {
                Some(Alias {
                    told: Binding::Typed(stands_for),
                    ..
                }) => {
                    if stands_for.starts_with(POINTS_TO) {
                        return self.type_receiver(stands_for, at);
                    }
                    name = stands_for;
                }
                // `type Options = { log: Logger }`
                Some(Alias { scope, .. })
                    if self.dialect.makers && self.class_named(name, scope.start).is_some() =>
                {
                    return Some(name.to_string());
                }
                Some(_) => return None,
                None => {
                    if self.dialect.member_types
                        && let Some(path) = self.named_classes.path(name, at)
                    {
                        return Some(path);
                    }
                    let is_marked = name.starts_with(['<', '(']) || name.ends_with(')');
                    let last = name.rsplit(['.', ':']).next().unwrap_or(name);
                    return Some(if is_marked || is_capitalized(last) {
                        name.to_string()
                    } else {
                        format!("<{name}>")
                    });
                }
            }
        }
        None
    }
}

/// Whether `node` is what a TypeScript alias stands for, written out:
/// `type Options = { log: Logger }`.
fn is_named_type(node: Node<'_>) -> bool {
    let is_aliased = |parent: Node<'_>| parent.kind() == "type_alias_declaration";
    node.kind() == "object_type" && node.parent().is_some_and(is_aliased)
}

/// `items[0]`: neither `items["name"]`, a member of an object, nor
/// `items[1:3]`, some of them.
fn item_shape(access: Node<'_>) -> Shape<'_> {
    let read = access.named_child(0);
    let index = access.named_child(1);
    let is_item = index.is_some_and(|index| {
        let is_text = index.kind() == "string" && access.kind() == "subscript_expression";
        !is_text && index.kind() != "slice"
    });
    read.filter(|_| is_item).map_or(Shape::Other, Shape::Item)
}

/// The first child of `node` of one of `kinds`.
fn child_of_kind<'t>(node: Node<'t>, kinds: &[&str]) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find(|child| kinds.contains(&child.kind()))
}

/// The type a JVM file names by `path`, as a receiver: the simple name, with
/// the outer types of a member type (`Outer.Zeta`, issue #126). One written
/// with its package is that type whatever the file imports, so the package
/// stays: `<com.x.Provider>`. `None` when the path names no type.
pub(crate) fn jvm_type(path: &str) -> Option<String> {
    let is_type = |name: &str| name.starts_with(char::is_uppercase);
    let last = path.rsplit('.').next()?;
    is_type(last).then(|| {
        if is_type(path) {
            path.to_string()
        } else {
            format!("<{path}>")
        }
    })
}

fn last_named_child(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).last()
}

/// Whether `body`, that of a function, is a block and no expression.
fn is_block(body: Node<'_>) -> bool {
    body.kind() == "statement_block"
}

/// The first expression among the children of `node`.
fn inner_expression(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| !child.is_extra())
}

/// The member an expression reads on `object`, by the names its grammar
/// gives both.
fn member_of<'t>(node: Node<'t>, object: &str, name: &str) -> Option<Shape<'t>> {
    let object = node.child_by_field_name(object)?;
    Some(Shape::Member(object, node.child_by_field_name(name)?))
}

/// The type the call `object.name()` creates an object of, when it is one to
/// the path of a type: `models.Repo()`, `qa.Outer.Zeta()`.
fn created_by_path(
    dialect: &Dialect,
    object: Node<'_>,
    name: Node<'_>,
    source: &[u8],
) -> Option<String> {
    let created = dialect.created?;
    if !is_capitalized(&node_text(name, source)) {
        return None;
    }
    created(&dotted_path(dialect, object, name, source)?.join("."))
}

/// The names of the path `object.name`, `None` for one read from anything but
/// a name.
fn dotted_path(
    dialect: &Dialect,
    object: Node<'_>,
    name: Node<'_>,
    source: &[u8],
) -> Option<Vec<String>> {
    let mut path = vec![node_text(name, source)];
    let mut current = object;
    loop {
        match shape_of(dialect, current, source) {
            Shape::Member(object, name) => {
                path.push(node_text(name, source));
                current = object;
            }
            Shape::Name(name) => {
                path.push(name);
                break;
            }
            _ => return None,
        }
    }
    path.reverse();
    Some(path)
}

/// `<motor_t>` → `motor_t`
fn unmarked(receiver: &str) -> String {
    receiver.replacen(['<', '>'], "", 2)
}

/// The call to `callee`, seen as a member or as a name.
fn call<'t>(dialect: &Dialect, callee: Node<'t>, source: &[u8]) -> Shape<'t> {
    match shape_of(dialect, callee, source) {
        Shape::Member(object, name) => Shape::Call(Some(object), name),
        Shape::Name(_) => Shape::Call(None, callee),
        _ => Shape::Other,
    }
}

/// The shape of `node`. The grammars name most expressions alike; what one
/// of them writes in its own way is told by its dialect.
fn shape_of<'t>(dialect: &Dialect, node: Node<'t>, source: &[u8]) -> Shape<'t> {
    if let Some(shape) = (dialect.shape)(node, source) {
        return shape;
    }
    let same = |inner: Option<Node<'t>>| inner.map_or(Shape::Other, Shape::Same);
    let of = |field: &str| {
        node.child_by_field_name(field)
            .map_or(Shape::Other, Shape::Of)
    };
    let member = |object: &str, name: &str| member_of(node, object, name).unwrap_or(Shape::Other);
    match node.kind() {
        "identifier" | "type_identifier" | "field_identifier" => {
            Shape::Name(node_text(node, source))
        }
        "this" => Shape::This,
        "super" => Shape::Super,
        "parenthesized_expression" | "await_expression" | "await" => same(inner_expression(node)),
        "object_creation_expression" | "cast_expression" => of("type"),
        "field_access" => member("object", "field"),
        "member_expression" => member("object", "property"),
        "member_access_expression" => member("expression", "name"),
        "attribute" => member("object", "attribute"),
        "field_expression" => member("argument", "field"),
        "array_access"
        | "subscript_expression"
        | "subscript"
        | "index_expression"
        | "element_access_expression" => item_shape(node),
        "method_invocation" => {
            let name = node.child_by_field_name("name");
            name.map_or(Shape::Other, |name| {
                Shape::Call(node.child_by_field_name("object"), name)
            })
        }
        "call_expression" | "call" | "invocation_expression" => {
            let callee = node
                .child_by_field_name("function")
                .or_else(|| node.child(0));
            // TypeScript's `await load<User>(id)` is read as
            // `(await load)<User>(id)`.
            let awaited = callee.filter(|callee| callee.kind() == "await_expression");
            let callee = awaited.and_then(inner_expression).or(callee);
            callee.map_or(Shape::Other, |callee| call(dialect, callee, source))
        }
        "null" | "none" | "null_literal" | "undefined" => Shape::Null,
        "string"
        | "string_literal"
        | "template_string"
        | "concatenated_string"
        | "regex"
        | "number"
        | "integer"
        | "float"
        | "true"
        | "false"
        | "boolean_literal"
        | "character_literal"
        | "char_literal"
        | "number_literal"
        | "class_literal" => Shape::Literal,
        "array"
        | "object"
        | "list"
        | "dictionary"
        | "set"
        | "tuple"
        | "list_comprehension"
        | "dictionary_comprehension"
        | "set_comprehension"
        | "generator_expression"
        | "array_creation_expression"
        | "initializer_list" => Shape::Container,
        _ => Shape::Other,
    }
}
