//! What a Groovy file declares: its types, their methods and properties, and
//! the functions and variables of a script.
//!
//! One pass over the tokens of the file gives its entities, the bytes each one
//! spans, and what it tells of the types of its names.

use std::ops::Range;

use super::tokens::{Code, Kind, Token};
use super::utils::extract_preceding_docstring;
use crate::models::{BUILTIN_RECEIVER, EntityKind, ImportScope, ParsedEntity, ReferenceIntent};
use crate::pipeline::parser::declared_types::{
    CONTAINER, DeclaredTypes, FILE, Read, THIS, Table, Told, jvm_type,
};
use crate::pipeline::parser::utils::is_capitalized;

/// How deep blocks are followed for what they declare.
const MAX_DEPTH: usize = 500;

/// How many tokens the parameters of a closure may have.
const MAX_LIST: usize = 256;

const PRIMITIVES: [&str; 9] = [
    "boolean", "byte", "char", "double", "float", "int", "long", "short", "void",
];

/// The words naming nothing, but after a dot.
const RESERVED: [&str; 55] = [
    "abstract",
    "as",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "continue",
    "def",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "false",
    "final",
    "finally",
    "float",
    "for",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "trait",
    "transient",
    "true",
    "try",
    "void",
    "volatile",
    "while",
];

pub(super) fn is_reserved(word: &str) -> bool {
    RESERVED.binary_search(&word).is_ok()
}

/// A file, as its entities record it.
pub(super) struct File<'s> {
    pub(super) source: &'s str,
    pub(super) path: &'s str,
    pub(super) repo: &'s str,
}

/// A property, for the accessors Groovy gives it.
#[derive(Debug)]
pub(super) struct Property {
    /// The index of its entity.
    pub(super) entity: usize,
    pub(super) is_boolean: bool,
    pub(super) is_final: bool,
}

/// What a file declares.
#[derive(Default)]
pub(super) struct Declared {
    pub(super) entities: Vec<ParsedEntity>,
    /// The bytes of each entity, by its index, one before those it holds.
    pub(super) spans: Vec<(Range<usize>, usize)>,
    pub(super) properties: Vec<Property>,
    /// For each token, whether it names what is declared there.
    pub(super) is_name: Vec<bool>,
    /// The bodies of the anonymous classes, with the type each is made from.
    pub(super) created: Vec<(Range<usize>, String)>,
    pub(super) types: DeclaredTypes,
    pub(super) imports: ImportScope,
}

/// Where a declaration is.
#[derive(Debug, Clone)]
struct Place {
    level: Level,
    /// The entity of the innermost named type around it.
    class: Option<usize>,
    /// The bytes of the body of the innermost type, named or not.
    body: Option<Range<usize>>,
    /// The bytes a variable declared there is visible in, up to their end.
    block: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    /// Among the statements of the file.
    File,
    /// In the body of a named type.
    Type,
    /// In that of an anonymous class, or of a constant of an enum.
    Anonymous,
    Code,
}

/// What precedes the type or the name of a declaration.
struct Header {
    /// The first token after the annotations.
    start: usize,
    /// The one after the modifiers.
    next: usize,
    is_def: bool,
    is_final: bool,
    /// It is a field, which has no accessors.
    has_visibility: bool,
}

/// A declaration whose name is found.
struct Named {
    /// Where it starts, and where the block it is in ends.
    start: usize,
    end: usize,
    header: Header,
    /// The type written before the name.
    written: Option<Written>,
    /// The index of the name.
    name: usize,
}

/// An entity to add.
struct New<'n> {
    kind: EntityKind,
    name: &'n str,
    /// Its first token after the annotations.
    start: usize,
    signature: Option<String>,
}

/// The type a declaration writes.
struct Written {
    path: String,
    is_array: bool,
}

impl Written {
    fn told(&self) -> Told {
        if self.is_array {
            Told::Written(CONTAINER.to_string())
        } else if PRIMITIVES.contains(&self.path.as_str()) {
            Told::Written(BUILTIN_RECEIVER.to_string())
        } else {
            // `Object` tells no more than `def`.
            Told::written(jvm_type(&self.path).filter(|name| name != "Object"))
        }
    }
}

pub(super) fn read(code: &Code<'_>, file: &File<'_>) -> Declared {
    let mut parser = Parser {
        code,
        file,
        lines: file.source.lines().collect(),
        types: DeclaredTypes::lexical(),
        assigned: Vec::new(),
        depth: 0,
        declared: Declared {
            is_name: vec![false; code.tokens.len()],
            ..Declared::default()
        },
    };
    let place = Place {
        level: Level::File,
        class: None,
        body: None,
        block: FILE,
    };
    parser.code(0..code.tokens.len(), &place);
    let types = parser.types.with_assigned(parser.assigned);
    let mut declared = parser.declared;
    for (bytes, entity) in &declared.spans {
        declared.entities[*entity].object_types = types.object_types(bytes.start, Some(bytes));
    }
    Declared { types, ..declared }
}

struct Parser<'s, 'c> {
    code: &'c Code<'s>,
    file: &'c File<'s>,
    lines: Vec<&'s str>,
    types: DeclaredTypes,
    /// The values given to names, with the byte each is given at.
    assigned: Vec<(String, Told, usize)>,
    depth: usize,
    declared: Declared,
}

impl<'s> Parser<'s, '_> {
    /// Reads the statements of a script, of a method or of a closure.
    fn code(&mut self, tokens: Range<usize>, place: &Place) {
        if self.depth >= MAX_DEPTH {
            return;
        }
        self.depth += 1;
        let end = tokens.end.min(self.code.tokens.len());
        let mut at = tokens.start;
        while at < end {
            at = self.statement(at, tokens.start, end, place).max(at + 1);
        }
        self.depth -= 1;
    }

    /// Reads what `at` starts, and gives the index after it.
    fn statement(&mut self, at: usize, start: usize, end: usize, place: &Place) -> usize {
        let is_start = at == start || self.starts_statement(at);
        let token = self.code.tokens[at];
        if token.is("{") {
            return self.block(at, end, place);
        }
        if token.kind != Kind::Word && !(is_start && token.is("@")) {
            return at + 1;
        }
        let is_file = place.level == Level::File;
        let next = match token.text {
            "import" | "package" if is_start && is_file => Some(self.import(at, end)),
            "new" => Some(self.creation(at, end, place)),
            "for" | "catch" | "try" if self.code.is(at + 1, "(") && self.can_declare(at) => {
                Some(self.scoped(at, end, place))
            }
            _ if is_start => self
                .declaration(at, end, place)
                .or_else(|| self.assignment(at, end, place)),
            // `if (x) Repo y = z`
            _ if !is_file && self.can_declare(at) => self.declaration(at, end, place),
            _ => None,
        };
        next.unwrap_or(at + 1)
    }

    /// Whether a statement starts at `at`.
    fn starts_statement(&self, at: usize) -> bool {
        let Some(previous) = self.code.before(at) else {
            return true;
        };
        let starts_line = self.starts_line(at);
        match previous.text {
            _ if previous.kind != Kind::Symbol => starts_line && !self.goes_on(at),
            ";" | "{" | "}" | "->" => true,
            // `expect: repo.find()`, `case 1:`
            ":" => starts_line || at >= 2 && self.is_name(at - 2) && self.starts_line(at - 2),
            // `import a.*`
            "*" if self.declared.is_name[at - 1] => starts_line,
            _ => starts_line && !self.goes_on(at),
        }
    }

    fn starts_line(&self, at: usize) -> bool {
        self.code.tokens[at].starts_line
    }

    /// Whether what precedes the token at `at` lets it start a type.
    fn can_declare(&self, at: usize) -> bool {
        self.code
            .before(at)
            .is_none_or(|previous| match previous.kind {
                Kind::Symbol => {
                    !matches!(previous.text, "." | "?." | "*." | ".&" | "::" | "@" | "<")
                }
                Kind::Word => !matches!(previous.text, "new" | "as" | "instanceof"),
                _ => false,
            })
    }

    /// Whether the token at `at`, the first of its line, goes on with the
    /// expression of the line before.
    fn goes_on(&self, at: usize) -> bool {
        let token = &self.code.tokens[at];
        let continues = match token.kind {
            Kind::Symbol => !matches!(
                token.text,
                "(" | "[" | "{" | "@" | "++" | "--" | "-" | "+" | "!" | "~" | "<" | ";" | "$"
            ),
            Kind::Word => matches!(
                token.text,
                "as" | "in" | "instanceof" | "extends" | "implements" | "throws"
            ),
            _ => false,
        };
        continues
            || self
                .code
                .before(at)
                .is_some_and(|previous| match previous.kind {
                    Kind::Symbol => {
                        !matches!(previous.text, ")" | "]" | "}" | "++" | "--" | ";" | ">")
                    }
                    Kind::Word => matches!(
                        previous.text,
                        "new" | "as" | "in" | "instanceof" | "extends" | "implements" | "throws"
                    ),
                    _ => false,
                })
    }

    /// The index after the expression starting at `at`: where its statement
    /// ends, or where a comma or a bracket ends it.
    fn end_of_value(&self, at: usize, end: usize) -> usize {
        let mut index = at;
        while index < end {
            let token = &self.code.tokens[index];
            let is_end =
                token.kind == Kind::Symbol && matches!(token.text, ";" | "," | ")" | "]" | "}");
            if is_end || index > at && token.starts_line && !self.goes_on(index) {
                return index;
            }
            index = self.code.after(index);
        }
        end
    }

    /// `package a.b`, `import a.b.C as D`, `import static a.b.C.*`: gives the
    /// index after it.
    fn import(&mut self, at: usize, end: usize) -> usize {
        let is_static = self.code.word_beside(at + 1) == Some("static");
        let first = at + 1 + usize::from(is_static);
        let mut path = String::new();
        let mut next = first;
        while next < end && !self.starts_line(next) {
            let token = &self.code.tokens[next];
            let is_of_path = match token.kind {
                Kind::Word => token.text != "as",
                _ => token.is(".") || token.is("*"),
            };
            if !is_of_path {
                break;
            }
            path.push_str(token.text);
            next += 1;
        }
        let alias = (self.code.word_beside(next) == Some("as"))
            .then(|| self.code.word_beside(next + 1))
            .flatten();
        next += if alias.is_some() { 2 } else { 0 };
        self.declared.is_name[at..next.min(end)].fill(true);

        let imports = &mut self.declared.imports;
        if self.code.tokens[at].text == "package" {
            imports.package = Some(path).filter(|path| !path.is_empty());
            return next;
        }
        let (singles, on_demand) = if is_static {
            (&mut imports.static_imports, &mut imports.static_wildcards)
        } else {
            (&mut imports.imports, &mut imports.wildcards)
        };
        if let Some(package) = path.strip_suffix(".*") {
            on_demand.push(package.to_string());
        } else if let Some(name) = alias.or(path.rsplit('.').next()).filter(|n| !n.is_empty()) {
            singles.push((name.to_string(), path.clone()));
        }
        next
    }

    /// Goes over the annotations and the modifiers `at` starts.
    fn header(&self, at: usize, end: usize) -> Header {
        let mut header = Header {
            start: at,
            next: at,
            is_def: false,
            is_final: false,
            has_visibility: false,
        };
        while header.next < end {
            let at = header.next;
            if self.code.is(at, "@") && self.code.word(at + 1).is_some_and(|w| w != "interface") {
                header.has_visibility |= self.code.word(at + 1) == Some("PackageScope");
                header.next = self.after_annotation(at);
                if header.start == at {
                    header.start = header.next;
                }
                continue;
            }
            match self.code.word(at) {
                Some("def") => header.is_def = true,
                // `var` may name something.
                Some("var") if self.code.word_beside(at + 1).is_some() => header.is_def = true,
                Some("final") => header.is_final = true,
                Some("private" | "protected" | "public") => header.has_visibility = true,
                Some(
                    "static" | "abstract" | "synchronized" | "transient" | "volatile" | "native"
                    | "strictfp",
                ) => {}
                Some("default" | "sealed") if self.code.word_beside(at + 1).is_some() => {}
                _ => break,
            }
            header.next += 1;
        }
        header.next = header.next.min(end);
        header.start = header.start.min(end);
        header
    }

    /// The index after the annotation at `at`.
    fn after_annotation(&self, at: usize) -> usize {
        let mut next = at + 2;
        while self.code.is(next, ".") && self.code.word(next + 1).is_some() {
            next += 2;
        }
        let has_arguments = self.code.is(next, "(") && !self.starts_line(next);
        if has_arguments {
            self.code.after(next)
        } else {
            next
        }
    }

    /// The simple names of the annotations among `tokens`.
    fn annotations(&self, tokens: Range<usize>) -> Vec<&'s str> {
        let named = |at: usize| {
            let mut name = at + 1;
            while self.code.is(name + 1, ".") && self.code.word(name + 2).is_some() {
                name += 2;
            }
            self.code.word(name)
        };
        tokens
            .filter(|&at| self.code.is(at, "@"))
            .filter_map(named)
            .collect()
    }

    /// Whether the token at `at` may name what is declared there.
    fn is_name(&self, at: usize) -> bool {
        self.code.word(at).is_some_and(|word| !is_reserved(word))
    }

    /// The type written at `at` and the index after it: `Map.Entry<K, V>[]`.
    /// Its name is capitalized, unless `any_case`.
    fn written_type(&self, at: usize, end: usize, any_case: bool) -> Option<(Written, usize)> {
        let first = self.code.word(at)?;
        let is_primitive = PRIMITIVES.contains(&first);
        if !is_primitive && is_reserved(first) {
            return None;
        }
        let mut path = first.to_string();
        let mut last = first;
        let mut next = at + 1;
        while self.code.is(next, ".") && self.is_name(next + 1) {
            last = self.code.word(next + 1)?;
            path.push('.');
            path.push_str(last);
            next += 2;
        }
        if !(is_primitive || any_case || is_capitalized(last)) {
            return None;
        }
        if self.code.is(next, "<") {
            next = self.code.after_type_arguments(next)?;
        }
        let mut is_array = false;
        while self.code.is(next, "[") && self.code.is(next + 1, "]") {
            is_array = true;
            next += 2;
        }
        if self.code.is(next, "...") {
            is_array = true;
            next += 1;
        }
        (next <= end).then_some((Written { path, is_array }, next))
    }

    /// The type, if one is written, and the index of the name of what `at`
    /// declares.
    fn typed_name(
        &self,
        at: usize,
        end: usize,
        any_case: bool,
    ) -> Option<(Option<Written>, usize)> {
        // `def "adds two numbers"()`
        let is_named = |name: usize| {
            let is_text = self.code.get(name).is_some_and(|t| t.kind == Kind::Text);
            name < end && (self.is_name(name) || is_text && self.code.is(name + 1, "("))
        };
        let is_beside = |name: usize| !self.starts_line(name);
        let typed = self
            .written_type(at, end, any_case)
            .filter(|(_, name)| is_named(*name) && is_beside(*name));
        match typed {
            Some((written, name)) => Some((Some(written), name)),
            None => is_named(at).then_some((None, at)),
        }
    }

    /// The type, the method, the property or the variable declared at `start`,
    /// or the initializer of a type: gives the index after it.
    fn declaration(&mut self, start: usize, end: usize, place: &Place) -> Option<usize> {
        let header = self.header(start, end);
        let at = header.next;
        if at >= end {
            return None;
        }
        if let Some((kind, name)) = self
            .type_keyword(at)
            .filter(|_| self.starts_statement(start))
        {
            let named = Named {
                start,
                end,
                header,
                written: None,
                name,
            };
            return Some(self.type_declaration(&named, kind, place));
        }
        let is_member = matches!(place.level, Level::Type | Level::Anonymous);
        if self.code.is(at, "{") && is_member {
            return Some(self.block(at, end, place));
        }
        if self.code.is(at, "(") && header.is_def {
            return Some(self.several(at, end, place));
        }
        // `<T> T find()`: `method` reads them.
        let at = if self.code.is(at, "<") {
            self.code.after_type_arguments(at)?
        } else {
            at
        };
        let (written, name) = self.typed_name(at, end, is_member)?;
        // An annotation may stand for the type: `@Override run() { … }`.
        let is_introduced = written.is_some() || at > start;
        let named = Named {
            start,
            end,
            header,
            written,
            name,
        };
        let is_call = self.code.is(name + 1, "(") && !self.starts_line(name + 1);
        if is_call {
            let is_constructor = is_member
                && place.class.is_some_and(|class| {
                    Some(self.declared.entities[class].name.as_str()) == self.code.word(name)
                });
            let is_method = place.level != Level::Code && (is_introduced || is_constructor);
            return is_method.then(|| self.method(&named, place)).flatten();
        }
        let is_variable = is_introduced && self.ends_name(name + 1, end);
        is_variable.then(|| self.variables(&named, place))
    }

    /// Whether the token at `at` may follow the name of a variable.
    fn ends_name(&self, at: usize, end: usize) -> bool {
        at >= end
            || self.code.get(at).is_none_or(|token| {
                token.starts_line
                    || token.is_word("in")
                    || token.kind == Kind::Symbol
                        && matches!(token.text, "=" | "," | ";" | "}" | ")" | ":" | "->")
            })
    }

    /// The kind of the type the keyword at `at` declares, and the index of its
    /// name.
    fn type_keyword(&self, at: usize) -> Option<(EntityKind, usize)> {
        let is_annotation = self.code.is(at, "@");
        let keyword = at + usize::from(is_annotation);
        let name = keyword + 1;
        let kind = match self.code.word(keyword)? {
            "interface" => EntityKind::GroovyInterface,
            _ if is_annotation => return None,
            "class" => EntityKind::GroovyClass,
            "trait" => EntityKind::GroovyTrait,
            "enum" => EntityKind::GroovyEnum,
            // A name elsewhere.
            "record" if ["(", "<"].iter().any(|after| self.code.is(name + 1, after)) => {
                EntityKind::GroovyClass
            }
            _ => return None,
        };
        self.code
            .word_beside(name)
            .filter(|name| !is_reserved(name))?;
        Some((kind, name))
    }

    /// The text of `tokens`, without the comments between them.
    fn text(&self, tokens: Range<usize>) -> String {
        let mut text = String::new();
        let mut end = None;
        for token in &self.code.tokens[tokens] {
            if end.is_some_and(|end| end < token.at) {
                text.push(' ');
            }
            text.push_str(token.text);
            end = Some(token.end());
        }
        text
    }

    /// Adds the entity `tokens` declare.
    fn entity(&mut self, new: New<'_>, tokens: &Range<usize>, place: &Place) -> usize {
        let name = new.name;
        let class = place.class.map(|class| &self.declared.entities[class]);
        let fqn = match (class, &self.declared.imports.package) {
            (Some(class), _) => format!("{}.{name}", class.fqn),
            (None, Some(package)) => format!("{package}.{name}"),
            (None, None) => name.to_string(),
        };
        let enclosing = class.map(|class| class.name.clone());
        let first = &self.code.tokens[tokens.start];
        let docstring = first
            .starts_line
            .then(|| extract_preceding_docstring(&self.lines, first.line - 1))
            .flatten();
        let last = self.code.tokens[tokens.end - 1].end_line();
        self.declared.entities.push(ParsedEntity::new(
            name,
            new.kind,
            fqn,
            new.signature,
            docstring,
            "groovy",
            self.file.path,
            self.code.tokens[new.start].line,
            last,
            enclosing,
            self.file.repo,
        ));
        let entity = self.declared.entities.len() - 1;
        self.declared.spans.push((self.code.bytes(tokens), entity));
        entity
    }

    /// The tokens from `start` to the one closing what `open` opens, or to
    /// `end` when none does.
    fn up_to_closing(&self, start: usize, open: usize, end: usize) -> Range<usize> {
        start..(self.code.closing(open) + 1).min(end)
    }

    /// The type parameters the `<` at `open` starts (`<T extends Item, K>`),
    /// visible in `scope`.
    fn type_parameters(&mut self, open: usize, scope: &Range<usize>) {
        let Some(end) = self.code.after_type_arguments(open) else {
            return;
        };
        let mut depth = 0usize;
        for at in open..end {
            let token = &self.code.tokens[at];
            let is_next = token.is("<") && depth == 0 || token.is(",") && depth == 1;
            depth = depth + usize::from(token.is("<")) - usize::from(token.is(">"));
            let Some(name) = self.code.word(at + 1).filter(|_| is_next) else {
                continue;
            };
            let bound = (self.code.word(at + 2) == Some("extends"))
                .then(|| self.written_type(at + 3, end, true))
                .flatten();
            self.types.add_type_parameter(
                name.to_string(),
                bound.map(|(bound, _)| bound.path),
                scope,
            );
        }
    }

    /// The supertypes written from `at` to the body of a type, each with the
    /// keyword before it, and the index after them.
    fn supertypes(&mut self, at: usize, end: usize) -> (Vec<(&'s str, String)>, usize) {
        let mut supertypes = Vec::new();
        let mut clause = "";
        let mut next = at;
        while next < end && !self.code.is(next, "{") {
            let token = self.code.tokens[next];
            let is_header = token.kind == Kind::Word
                || token.kind == Kind::Symbol
                    && matches!(token.text, "<" | "," | "(" | "@" | "." | "?" | ">");
            if !is_header {
                break;
            }
            if matches!(token.text, "extends" | "implements" | "permits") {
                clause = token.text;
                next += 1;
            } else if token.is("<") {
                next = self.code.after_type_arguments(next).unwrap_or(next + 1);
            } else if let Some((written, after)) = self.written_type(next, end, true) {
                supertypes.push((clause, written.path));
                // Its type arguments are references like any other.
                let mut named = next;
                while named < after && !self.code.is(named, "<") {
                    self.declared.is_name[named] = true;
                    named += 1;
                }
                next = after;
            } else {
                next = self.code.after(next);
            }
        }
        (supertypes, next)
    }

    /// The type `named`: gives the index after it.
    fn type_declaration(&mut self, named: &Named, kind: EntityKind, place: &Place) -> usize {
        let &Named {
            start,
            end,
            ref header,
            name,
            ..
        } = named;
        let line = self.code.tokens[header.start].line;
        self.declared.is_name[name] = true;
        let (supertypes, next) = self.supertypes(name + 1, end);
        let has_body = self.code.is(next, "{") && next < end;
        let tokens = if has_body {
            self.up_to_closing(start, next, end)
        } else {
            start..next.min(end)
        };
        let type_name = self.code.tokens[name].text;
        if self.code.is(name + 1, "<") {
            self.type_parameters(name + 1, &self.code.bytes(&tokens));
        }
        let is_interface = kind == EntityKind::GroovyInterface;
        let is_enum = kind == EntityKind::GroovyEnum;
        let new = New {
            kind,
            name: type_name,
            start: header.start,
            signature: None,
        };
        let entity = self.entity(new, &tokens, place);

        let inherited = supertypes.iter().filter(|(clause, _)| *clause != "permits");
        let inherited = inherited.map(|(_, path)| path.clone()).collect();
        let mut extended = 0;
        for (clause, path) in supertypes {
            let intent = match clause {
                "implements" => ReferenceIntent::Implements {
                    interface: path,
                    line,
                },
                // A class has one superclass.
                "extends" if is_interface || extended == 0 => {
                    extended += 1;
                    ReferenceIntent::Extends { parent: path, line }
                }
                _ => continue,
            };
            self.declared.entities[entity]
                .reference_intents
                .push(intent);
        }
        if !has_body {
            return tokens.end;
        }

        let body = self.code.bytes(&(next..tokens.end));
        self.types
            .add_class(Some(type_name.to_string()), inherited, body.clone());
        let annotations = self.annotations(start..header.start);
        self.types.add_logger(annotations, &body);
        // The components of a record are its fields.
        if self.code.is(name + 1, "(") {
            for part in self.code.parts(name + 1) {
                self.parameter(part, &body, true, place);
            }
        }
        let place = Place {
            level: Level::Type,
            class: Some(entity),
            block: body.clone(),
            body: Some(body),
        };
        let close = self.code.closing(next).min(end);
        let first = if is_enum {
            self.constants(next + 1, close, &place)
        } else {
            next + 1
        };
        self.members(first..close, &place);
        tokens.end
    }

    /// Goes over the constants an enum starts with, whose bodies may declare
    /// methods.
    fn constants(&mut self, start: usize, end: usize, place: &Place) -> usize {
        let mut at = start;
        while at < end {
            let name = self.header(at, end).next;
            if !self.is_name(name) || name >= end {
                break;
            }
            let arguments = self.code.is(name + 1, "(").then_some(name + 1);
            let after_arguments = arguments.map_or(name + 1, |open| self.code.after(open));
            let body = self
                .code
                .is(after_arguments, "{")
                .then_some(after_arguments);
            let next = body.map_or(after_arguments, |open| self.code.after(open));
            let is_constant = next >= end
                || self.starts_line(next)
                || [",", ";"].iter().any(|after| self.code.is(next, after));
            if !is_constant {
                break;
            }
            self.declared.is_name[name] = true;
            if let Some(open) = arguments {
                self.code(open + 1..self.code.closing(open).min(end), &in_code(place));
            }
            if let Some(open) = body {
                self.anonymous(open, end, None, place);
            }
            if !self.code.is(next, ",") {
                return next.min(end);
            }
            at = next + 1;
        }
        at.min(end)
    }

    /// The body, opened at `open`, of a class made from the type `created`.
    fn anonymous(&mut self, open: usize, end: usize, created: Option<String>, place: &Place) {
        let tokens = self.up_to_closing(open, open, end);
        let body = self.code.bytes(&tokens);
        let inherited = created.iter().cloned().collect();
        self.types.add_class(None, inherited, body.clone());
        if let Some(created) = created {
            let types = std::slice::from_ref(&created);
            self.types.add_object(types, body.clone());
            self.declared.created.push((body.clone(), created));
        }
        let place = Place {
            level: Level::Anonymous,
            class: place.class,
            block: body.clone(),
            body: Some(body),
        };
        self.members(open + 1..self.code.closing(open).min(end), &place);
    }

    fn members(&mut self, tokens: Range<usize>, place: &Place) {
        if self.depth >= MAX_DEPTH {
            return;
        }
        self.depth += 1;
        let mut at = tokens.start;
        while at < tokens.end {
            let next = self.declaration(at, tokens.end, place);
            at = next.unwrap_or_else(|| {
                let next = self.end_of_value(at, tokens.end).max(at + 1);
                self.code(at..next, &in_code(place));
                next
            });
        }
        self.depth -= 1;
    }

    /// The method or the function `named`: gives the index after it, `None`
    /// when it is a call.
    fn method(&mut self, named: &Named, place: &Place) -> Option<usize> {
        let &Named {
            start,
            end,
            ref header,
            name,
            ..
        } = named;
        let open = name + 1;
        let mut next = self.code.closing(open) + 1;
        if next > end {
            return None;
        }
        if self.code.word(next) == Some("throws") {
            next = self.end_of_types(next + 1, end);
        }
        let signature = self.text(header.start..next);
        // `String value() default "x"`
        if self.code.word_beside(next) == Some("default") {
            next = self.end_of_value(next + 1, end);
        }
        let has_body = self.code.is(next, "{") && next < end;
        if !has_body && place.level != Level::Type {
            return None;
        }
        let tokens = if has_body {
            self.up_to_closing(start, next, end)
        } else {
            start..next
        };
        self.declared.is_name[name] = true;
        if self.code.is(header.next, "<") {
            self.type_parameters(header.next, &self.code.bytes(&tokens));
        }
        let token = self.code.tokens[name];
        let method_name = match token.kind {
            Kind::Text => token.text.trim_matches(['"', '\'']),
            _ => token.text,
        };
        let new = New {
            kind: EntityKind::GroovyMethod,
            name: method_name,
            start: header.start,
            signature: Some(signature),
        };
        self.entity(new, &tokens, place);

        let returned = named.written.as_ref().map_or(Told::Unknown, Written::told);
        match &place.body {
            Some(body) => self
                .types
                .add_method(method_name.to_string(), returned, body),
            None => self
                .types
                .add_function(method_name.to_string(), returned, &place.block),
        }
        let scope = self.code.bytes(&(open..tokens.end));
        for part in self.code.parts(open) {
            self.parameter(part, &scope, false, place);
        }
        if has_body {
            let place = Place {
                block: scope,
                ..in_code(place)
            };
            self.code(next + 1..self.code.closing(next).min(end), &place);
        }
        Some(tokens.end)
    }

    /// The index after the types separated by commas `at` starts.
    fn end_of_types(&self, at: usize, end: usize) -> usize {
        let mut next = at;
        while let Some((_, after)) = self.written_type(next, end, true) {
            next = after;
            if !self.code.is(next, ",") {
                break;
            }
            next += 1;
        }
        next
    }

    /// A parameter of a method or of a closure, or a component of a record.
    fn parameter(
        &mut self,
        tokens: Range<usize>,
        scope: &Range<usize>,
        is_field: bool,
        place: &Place,
    ) {
        let header = self.header(tokens.start, tokens.end);
        let Some((written, name)) = self
            .typed_name(header.next, tokens.end, true)
            .filter(|(_, name)| self.is_name(*name))
        else {
            return;
        };
        self.declared.is_name[name] = true;
        let told = written.as_ref().map_or(Told::Unknown, Written::told);
        let variable = self.code.tokens[name].text.to_string();
        if is_field {
            self.types.add_member(variable, told, scope);
        } else {
            self.types.add_variable(variable, told, scope);
        }
        if self.code.is(name + 1, "=") {
            let place = Place {
                block: scope.clone(),
                ..in_code(place)
            };
            self.code(name + 2..tokens.end, &place);
        }
    }

    /// The variables or the properties `Type a = …, b` declares, `named`
    /// being the first one: gives the index after them.
    fn variables(&mut self, named: &Named, place: &Place) -> usize {
        let Named { header, end, .. } = named;
        let end = *end;
        let written = named.written.as_ref();
        let (mut start, mut first, mut name) = (named.start, header.start, named.name);
        loop {
            let value = self.code.is(name + 1, "=").then(|| {
                let at = name + 2;
                at..self.end_of_value(at, end)
            });
            let next = value.as_ref().map_or(name + 1, |value| value.end);
            let variable = self.code.tokens[name].text;
            self.declared.is_name[name] = true;
            if matches!(place.level, Level::File | Level::Type) {
                let new = New {
                    kind: EntityKind::GroovyProperty,
                    name: variable,
                    start: first,
                    signature: None,
                };
                let entity = self.entity(new, &(start..next), place);
                let is_property = place.level == Level::Type
                    && !header.has_visibility
                    && place.class.is_some_and(|class| {
                        self.declared.entities[class].kind != EntityKind::GroovyInterface
                    });
                if is_property {
                    self.declared.properties.push(Property {
                        entity,
                        is_boolean: written.is_some_and(|written| {
                            matches!(written.path.as_str(), "boolean" | "Boolean")
                                && !written.is_array
                        }),
                        is_final: header.is_final,
                    });
                }
            }

            let told = match (written.map(Written::told), &value) {
                (Some(Told::Unknown) | None, Some(value)) => self.shown(value),
                (Some(told), _) => told,
                (None, None) => Told::Nothing,
            };
            let from_here = self.code.tokens[name].at..place.block.end;
            match (&place.body, place.level) {
                (Some(body), Level::Type | Level::Anonymous) => {
                    self.types.add_member(variable.to_string(), told, body);
                }
                (_, Level::File) => self.types.add_variable(variable.to_string(), told, &FILE),
                _ => self
                    .types
                    .add_variable(variable.to_string(), told, &from_here),
            }
            if let Some(value) = value {
                self.code(value, &in_code(place));
            }
            let has_other = self.code.is(next, ",") && next + 1 < end && self.is_name(next + 1);
            if !has_other {
                return next;
            }
            (start, first, name) = (next + 1, next + 1, next + 1);
        }
    }

    /// `def (a, b) = pair`: gives the index after the names.
    fn several(&mut self, open: usize, end: usize, place: &Place) -> usize {
        let block = self.code.tokens[open].at..place.block.end;
        let scope = if place.level == Level::File {
            FILE
        } else {
            block
        };
        for part in self.code.parts(open) {
            self.parameter(part, &scope, false, place);
        }
        (self.code.closing(open) + 1).min(end)
    }

    /// `repo = new Repo()`, `this.repo = …`: what it tells of the name, for
    /// the one declaring it. Gives the index of the value.
    fn assignment(&mut self, at: usize, end: usize, place: &Place) -> Option<usize> {
        let is_member = self.code.word(at) == Some("this") && self.code.is(at + 1, ".");
        let name = at + if is_member { 2 } else { 0 };
        let assigned = name + 1;
        if !(self.code.is(assigned, "=") && self.is_name(name) && assigned + 1 < end) {
            return None;
        }
        let value = assigned + 1..self.end_of_value(assigned + 1, end);
        let told = self.shown(&value);
        // Where only the member of that name is visible.
        let seen_at = match &place.body {
            Some(body) if is_member => body.start,
            _ => self.code.tokens[name].at,
        };
        let variable = self.code.tokens[name].text.to_string();
        self.assigned.push((variable, told, seen_at));
        Some(value.start)
    }

    /// What the value `tokens` write shows of its type.
    fn shown(&self, tokens: &Range<usize>) -> Told {
        let Some(first) = self.code.get(tokens.start).filter(|_| !tokens.is_empty()) else {
            return Told::Unknown;
        };
        let copied = |table: Table, name: &str| {
            Told::Copied(Read {
                table,
                name: name.to_string(),
                at: first.at,
            })
        };
        let literal = || Told::Shown(BUILTIN_RECEIVER.to_string());
        let ends = |index: usize| index == tokens.end;
        // `x as Repo`
        if tokens.len() > 2
            && let Some(cast) = (tokens.start..tokens.end)
                .rev()
                .take(MAX_LIST)
                .find(|&index| self.code.tokens[index].is_word("as"))
            && let Some((written, next)) = self.written_type(cast + 1, tokens.end, false)
            && ends(next)
        {
            return shown_as(&written);
        }
        match first.kind {
            Kind::Text | Kind::Number if tokens.len() == 1 => literal(),
            Kind::Symbol if first.is("[") && ends(self.code.after(tokens.start)) => {
                Told::Shown(CONTAINER.to_string())
            }
            // `(Repo) x`
            Kind::Symbol if first.is("(") => match self.cast(tokens.start, tokens.end) {
                Some(written) => shown_as(&written),
                None => Told::Unknown,
            },
            Kind::Word => match (first.text, tokens.len()) {
                ("null", 1) => Told::Nothing,
                ("true" | "false", 1) => literal(),
                ("this", 1) => copied(Table::Names, THIS),
                (name, 1) if !is_reserved(name) => copied(Table::Names, name),
                ("new", _) => match self.written_type(tokens.start + 1, tokens.end, true) {
                    Some((_, next)) if self.code.is(next, "[") => {
                        Told::Shown(CONTAINER.to_string())
                    }
                    Some((written, next)) if self.code.is(next, "(") => {
                        let after = self.code.after(next);
                        let has_body = self.code.is(after, "{");
                        let is_whole = ends(after) || has_body && ends(self.code.after(after));
                        if is_whole {
                            shown_as(&written)
                        } else {
                            Told::Unknown
                        }
                    }
                    _ => Told::Unknown,
                },
                ("this", _) if self.code.is(tokens.start + 1, ".") => {
                    let name = tokens.start + 2;
                    let is_call = self.code.is(name + 1, "(") && ends(self.code.after(name + 1));
                    match self.code.word(name) {
                        Some(word) if ends(name + 1) => copied(Table::Members, word),
                        Some(word) if is_call => copied(Table::Methods, word),
                        _ => Told::Unknown,
                    }
                }
                (name, _)
                    if !is_reserved(name)
                        && self.code.is(tokens.start + 1, "(")
                        && ends(self.code.after(tokens.start + 1)) =>
                {
                    copied(Table::Functions, name)
                }
                _ => Told::Unknown,
            },
            _ => Told::Unknown,
        }
    }

    /// The type of the cast the `(` at `open` starts, a value following it:
    /// `(Repo) x`.
    fn cast(&self, open: usize, end: usize) -> Option<Written> {
        let close = self.code.closing(open);
        let (written, next) = self.written_type(open + 1, end, false)?;
        let is_value = |token: &Token<'_>| token.kind != Kind::Symbol || token.is("(");
        let is_cast = next == close
            && close + 1 < end
            && self.code.get(close + 1).is_some_and(is_value)
            // Not `(MAX) in x`.
            && self.code.word(close + 1).is_none_or(|word| {
                !is_reserved(word) || matches!(word, "this" | "new" | "null")
            });
        is_cast.then_some(written)
    }

    /// `new Repo(…) { … }`: gives the index after it.
    fn creation(&mut self, at: usize, end: usize, place: &Place) -> usize {
        let Some((written, next)) = self.written_type(at + 1, end, true) else {
            return at + 1;
        };
        if !self.code.is(next, "(") || next >= end {
            return next;
        }
        let close = self.code.closing(next).min(end);
        self.code(next + 1..close, &in_code(place));
        let body = close + 1;
        let has_body = body < end && self.code.is(body, "{") && !self.starts_line(body);
        if !has_body {
            return body.min(end);
        }
        self.anonymous(body, end, Some(written.path), place);
        self.code.after(body).min(end)
    }

    /// `for (x in xs) { … }`, `catch (A | B e) { … }`, `try (Repo r = …) { … }`:
    /// the variables declared between the parentheses are visible in what
    /// follows them. Gives the index after it.
    fn scoped(&mut self, at: usize, end: usize, place: &Place) -> usize {
        let open = at + 1;
        let close = self.code.closing(open).min(end);
        let body = close + 1;
        let after = if self.code.is(body, "{") {
            self.code.after(body)
        } else {
            self.end_of_value(body.min(end), end)
        };
        let after = after.clamp(open, end);
        let scope = self.code.bytes(&(open..after));
        let place = Place {
            block: scope.clone(),
            ..in_code(place)
        };
        let mut first = open + 1;
        let is_last = |name: usize| {
            name + 1 == close
                || self.code.is(name + 1, ":")
                || self.code.word(name + 1) == Some("in")
        };
        if self.code.word(at) == Some("catch") {
            // Several types tell none.
            let name = close.saturating_sub(1);
            let typed = self.typed_name(self.header(first, close).next, close, false);
            let told = match typed {
                Some((Some(written), typed)) if typed == name => written.told(),
                _ => Told::Unknown,
            };
            if name > open && self.is_name(name) {
                self.declared.is_name[name] = true;
                let variable = self.code.tokens[name].text.to_string();
                self.types.add_variable(variable, told, &scope);
            }
            first = close;
        } else if self.code.word(at) == Some("for")
            && let Some((_, name)) = self
                .typed_name(self.header(first, close).next, close, true)
                .filter(|(_, name)| is_last(*name))
        {
            self.parameter(first..name + 1, &scope, false, &place);
            first = name + 1;
        }
        self.code(first..close, &place);
        self.code(close + 1..after, &place);
        after
    }

    /// The block or the closure the `{` at `open` starts: gives the index
    /// after it.
    fn block(&mut self, open: usize, end: usize, place: &Place) -> usize {
        let tokens = self.up_to_closing(open, open, end);
        let close = self.code.closing(open).min(end);
        let scope = self.code.bytes(&tokens);
        let place = Place {
            block: scope.clone(),
            ..in_code(place)
        };
        let arrow = self.arrow(open + 1, close);
        if let Some(arrow) = arrow {
            let mut first = open + 1;
            let mut index = first;
            while index <= arrow {
                if index == arrow || self.code.is(index, ",") {
                    self.parameter(first..index, &scope, false, &place);
                    first = index + 1;
                }
                index = self.code.after(index);
            }
        }
        self.code(arrow.map_or(open + 1, |arrow| arrow + 1)..close, &place);
        tokens.end
    }

    /// The index of the `->` ending the parameters of the closure whose first
    /// token is at `at`.
    fn arrow(&self, at: usize, end: usize) -> Option<usize> {
        let mut index = at;
        while index < end.min(at + MAX_LIST) {
            let token = self.code.get(index)?;
            if token.is("->") {
                return Some(index);
            }
            let is_parameter = match token.kind {
                Kind::Word => !matches!(token.text, "return" | "if" | "for" | "case"),
                Kind::Symbol => matches!(
                    token.text,
                    "," | "." | "<" | ">" | "?" | "[" | "]" | "(" | "@" | "=" | "..." | "{" | "-"
                ),
                _ => true,
            };
            if !is_parameter {
                return None;
            }
            index = self.code.after(index);
        }
        None
    }
}

/// `place`, among the statements of a body.
fn in_code(place: &Place) -> Place {
    Place {
        level: Level::Code,
        ..place.clone()
    }
}

fn shown_as(written: &Written) -> Told {
    match written.told() {
        Told::Written(name) => Told::Shown(name),
        told => told,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reserved_words_are_sorted() {
        assert!(RESERVED.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(is_reserved("while") && is_reserved("abstract") && !is_reserved("repo"));
    }
}
