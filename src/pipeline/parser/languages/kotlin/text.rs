//! The text the Kotlin grammar (tree-sitter-kotlin-ng 1.1.0) is given.
//!
//! The grammar does not know a number of valid constructs, and one of them is
//! enough for the classes around it to be lost: a member on the line of the
//! brace that ends its class, a name that is a keyword elsewhere
//! (`open(file)`), a context parameter, a `$$"…"` string. [`text_to_parse`]
//! writes each of them as one the grammar knows, byte for byte, so that the
//! positions of the tree are those of the source, which every name, signature
//! and comment is read from.

use std::borrow::Cow;
use std::ops::Range;

/// The words Kotlin reads as a modifier only before what they modify.
const MODIFIERS: [&str; 28] = [
    "abstract",
    "actual",
    "annotation",
    "companion",
    "const",
    "crossinline",
    "data",
    "enum",
    "expect",
    "external",
    "final",
    "infix",
    "inline",
    "inner",
    "internal",
    "lateinit",
    "noinline",
    "open",
    "operator",
    "override",
    "private",
    "protected",
    "public",
    "sealed",
    "suspend",
    "tailrec",
    "value",
    "vararg",
];

/// The modifiers of a parameter.
const PARAMETER_MODIFIERS: [&str; 3] = ["crossinline", "noinline", "vararg"];

/// The words the scanner of the grammar looks for at the start of a line, and
/// finds in any name made of one and of something else than a letter (`in1`).
const SCANNED: [&str; 9] = [
    "as",
    "by",
    "constructor",
    "else",
    "get",
    "in",
    "instanceof",
    "set",
    "where",
];

/// A piece of code, comments and white space aside.
#[derive(Clone, Copy, Debug)]
struct Token {
    kind: Kind,
    start: usize,
    end: usize,
    /// Whether it is the first of its line.
    starts_line: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// A keyword or a name.
    Word,
    /// A name between backticks.
    Quoted,
    /// A number, a character or a string.
    Literal,
    /// Any other character.
    Symbol(u8),
}

/// What surrounds the token after the last one of a sequence.
const NOTHING: Token = Token {
    kind: Kind::Symbol(0),
    start: 0,
    end: 0,
    starts_line: true,
};

/// What the brackets around a token hold.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Block {
    /// None: the declarations of the file, or the statements of a script.
    File,
    /// The members of a class, an interface, an object or an enum entry.
    Class,
    /// The entries of a `when`.
    When,
    /// Statements, arguments, parameters.
    Other,
}

/// The last declaration written at a level of brackets.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Declared {
    Nothing,
    /// A class, an interface or an object, its body not found yet.
    Type,
    Member,
}

struct Level {
    block: Block,
    declared: Declared,
}

/// The text of a Kotlin file as it is indexed: its last line ended, and the
/// brace that ends a class set apart from the member before it.
///
/// The scanner of the grammar looks for the white space after an annotation
/// beyond the end of a file that has none, and never returns.
pub(crate) fn file_text(mut source: String) -> String {
    if !source.ends_with('\n') {
        source.push('\n');
    }
    let mut writer = Writer::new(&source);
    writer.rewrite();
    let missing = writer.missing_spaces;
    for at in missing.into_iter().rev() {
        source.insert(at, ' ');
    }
    source
}

/// The text to give the grammar for `source`, of the same length.
pub(crate) fn text_to_parse(source: &str) -> Cow<'_, str> {
    let mut writer = Writer::new(source);
    writer.rewrite();
    if writer.text == source.as_bytes() {
        return Cow::Borrowed(source);
    }
    // Every byte written replaces a whole character of one byte.
    String::from_utf8(writer.text).map_or(Cow::Borrowed(source), Cow::Owned)
}

/// The annotations the grammar misreads, left out of the text it is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hidden {
    /// Where what they are on starts.
    pub target: usize,
    /// The bytes of each, in the source.
    pub annotations: Vec<Range<usize>>,
    /// Those of the modifiers left out with them, which name nothing.
    modifiers: Vec<Range<usize>>,
}

/// Blanks in `text`, given for `source`, the annotations of the expressions at
/// `expressions` that are no annotated expressions.
///
/// The grammar may read the only argument of an annotation as a value, and
/// what follows it as an operation on this one: `@Suppress` on the value of
/// `("x") class User { … }`, or on that of `internal val user`. The class is
/// then lost.
pub(crate) fn hide_annotations(
    source: &str,
    text: &mut String,
    expressions: &[Range<usize>],
) -> Vec<Hidden> {
    let mut writer = Writer::new(source);
    let Some(tokens) = writer.lex().pop() else {
        return Vec::new();
    };
    writer.text = std::mem::take(text).into_bytes();
    let code = Code::new(source.as_bytes(), &tokens);
    let is_of_file = code.is_of_file();
    let mut hidden: Vec<Hidden> = Vec::new();
    for expression in expressions {
        // `@A @B("x") class User`: an annotated expression in another.
        let is_hidden = hidden
            .last()
            .is_some_and(|last| last.target > expression.start);
        let first = tokens.binary_search_by_key(&expression.start, |token| token.start);
        let Some(first) = first.ok().filter(|_| !is_hidden) else {
            continue;
        };
        if let Some(misread) = code.misread_annotations(first, expression.end, is_of_file[first]) {
            for bytes in misread.annotations.iter().chain(&misread.modifiers) {
                writer.blank(bytes.start, bytes.end);
            }
            hidden.push(misread);
        }
    }
    *text = String::from_utf8(writer.text).unwrap_or_else(|_| source.to_string());
    hidden
}

/// The dotted names the code of `source` writes, each with the byte it is at.
pub(crate) fn names(source: &str) -> Vec<(usize, String)> {
    let mut names: Vec<(usize, String)> = Vec::new();
    for tokens in Writer::new(source).lex() {
        let code = Code::new(source.as_bytes(), &tokens);
        let words = (0..tokens.len()).filter(|&i| tokens[i].kind == Kind::Word);
        for i in words.filter(|&i| !code.is(i.wrapping_sub(1), b'.')) {
            let mut last = i;
            while code.is(last + 1, b'.')
                && tokens.get(last + 2).is_some_and(|t| t.kind == Kind::Word)
            {
                last += 2;
            }
            let path = (i..=last).step_by(2).map(|i| code.word(i));
            names.push((tokens[i].start, path.collect::<Vec<_>>().join(".")));
        }
    }
    names.sort_unstable();
    names
}

/// What the lexer is in.
enum Inside {
    /// The file, or the `${…}` of a string with its braces still open.
    Code { tokens: Vec<Token>, braces: usize },
    /// A string opened by `quotes` quotes, whose templates start with
    /// `dollars` dollars.
    Text {
        start: usize,
        starts_line: bool,
        quotes: usize,
        dollars: usize,
    },
}

impl Inside {
    fn code() -> Self {
        Self::Code {
            tokens: Vec::new(),
            braces: 0,
        }
    }
}

struct Writer<'a> {
    source: &'a [u8],
    text: Vec<u8>,
    /// Where the source needs a space for the text to have a semicolon.
    missing_spaces: Vec<usize>,
}

impl<'a> Writer<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source: source.as_bytes(),
            text: source.as_bytes().to_vec(),
            missing_spaces: Vec::new(),
        }
    }

    fn rewrite(&mut self) {
        for tokens in self.lex() {
            let code = Code::new(self.source, &tokens);
            self.rewrite_code(&code);
        }
    }

    fn byte(&self, at: usize) -> u8 {
        self.source.get(at).copied().unwrap_or_default()
    }

    /// How many times `byte` is repeated from `at` on.
    fn run_of(&self, byte: u8, at: usize) -> usize {
        self.source[at..].iter().take_while(|b| **b == byte).count()
    }

    fn blank(&mut self, from: usize, to: usize) {
        for byte in &mut self.text[from..to] {
            if !byte.is_ascii_whitespace() {
                *byte = b' ';
            }
        }
    }

    /// The tokens of the file and of each template of its strings.
    fn lex(&mut self) -> Vec<Vec<Token>> {
        let mut sequences = Vec::new();
        let mut around: Vec<Inside> = Vec::new();
        let mut inside = Inside::code();
        let mut starts_line = true;
        let mut at = 0;
        while at < self.source.len() {
            match &mut inside {
                Inside::Text {
                    start,
                    starts_line: text_starts_line,
                    quotes,
                    dollars,
                } => {
                    let (end, next) = self.end_of_text(at, *quotes, *dollars);
                    at = next;
                    if end {
                        let string = Token {
                            kind: Kind::Literal,
                            start: *start,
                            end: at,
                            starts_line: *text_starts_line,
                        };
                        inside = around.pop().unwrap_or(Inside::code());
                        if let Inside::Code { tokens, .. } = &mut inside {
                            tokens.push(string);
                        }
                        starts_line = false;
                    } else {
                        around.push(std::mem::replace(&mut inside, Inside::code()));
                        starts_line = false;
                    }
                }
                Inside::Code { tokens, braces } => {
                    let byte = self.byte(at);
                    if byte == b'\n' {
                        starts_line = true;
                        at += 1;
                        continue;
                    }
                    if byte.is_ascii_whitespace() {
                        at += 1;
                        continue;
                    }
                    if let Some(end) = self.end_of_comment(at) {
                        at = end;
                        continue;
                    }
                    let dollars = self.run_of(b'$', at);
                    if self.byte(at + dollars) == b'"' {
                        self.blank(at, at + dollars);
                        let start = at;
                        at += dollars;
                        let quotes = if self.run_of(b'"', at) >= 3 { 3 } else { 1 };
                        at += quotes;
                        let text = Inside::Text {
                            start,
                            starts_line,
                            quotes,
                            dollars: dollars.max(1),
                        };
                        around.push(std::mem::replace(&mut inside, text));
                        continue;
                    }
                    match byte {
                        b'}' if *braces == 0 && !around.is_empty() => {
                            sequences.push(std::mem::take(tokens));
                            at += 1;
                            if let Some(text) = around.pop() {
                                inside = text;
                            }
                            continue;
                        }
                        b'}' => *braces = braces.saturating_sub(1),
                        b'{' => *braces += 1,
                        _ => {}
                    }
                    let (kind, end) = self.token(at);
                    tokens.push(Token {
                        kind,
                        start: at,
                        end,
                        starts_line,
                    });
                    starts_line = false;
                    at = end;
                }
            }
        }
        around.push(inside);
        sequences.extend(around.into_iter().filter_map(|inside| match inside {
            Inside::Code { tokens, .. } => Some(tokens),
            Inside::Text { .. } => None,
        }));
        sequences
    }

    /// The end of the comment that starts at `at`, if one does.
    fn end_of_comment(&self, at: usize) -> Option<usize> {
        let rest = &self.source[at..];
        if rest.starts_with(b"//") {
            let length = rest.iter().position(|byte| *byte == b'\n');
            return Some(at + length.unwrap_or(rest.len()));
        }
        if !rest.starts_with(b"/*") {
            return None;
        }
        let mut depth = 1;
        let mut end = 2;
        while depth > 0 && end < rest.len() {
            if rest[end..].starts_with(b"/*") {
                depth += 1;
                end += 2;
            } else if rest[end..].starts_with(b"*/") {
                depth -= 1;
                end += 2;
            } else {
                end += 1;
            }
        }
        Some(at + end)
    }

    /// Reads the string that goes on at `at` until its end (`true`) or the
    /// code of a template, and gives where to go on.
    ///
    /// The grammar knows neither the dollars before a string, which say how
    /// many start a template in it, nor a string ending with quotes of its own.
    fn end_of_text(&mut self, mut at: usize, quotes: usize, dollars: usize) -> (bool, usize) {
        while at < self.source.len() {
            match self.byte(at) {
                b'\\' if quotes == 1 => at += 2,
                b'\n' if quotes == 1 => return (true, at),
                b'"' => {
                    let run = self.run_of(b'"', at);
                    if quotes == 1 {
                        return (true, at + 1);
                    }
                    if run >= 3 {
                        if run > 4 {
                            self.blank(at, at + run - 3);
                        }
                        return (true, at + run);
                    }
                    at += run;
                }
                b'$' => {
                    let run = self.run_of(b'$', at);
                    let next = self.byte(at + run);
                    let is_template =
                        run >= dollars && (next == b'{' || next == b'`' || starts_word(next));
                    if dollars > 1 {
                        self.blank(at, at + run - usize::from(is_template));
                    }
                    at += run;
                    if is_template && next == b'{' {
                        return (false, at + 1);
                    }
                }
                _ => at += 1,
            }
        }
        (true, self.source.len())
    }

    /// The kind and the end of the token at `at`, strings aside.
    fn token(&self, at: usize) -> (Kind, usize) {
        let rest = &self.source[at..];
        let length_while = |from: usize, belongs: &dyn Fn(u8) -> bool| {
            from + rest[from..].iter().take_while(|b| belongs(**b)).count()
        };
        match rest[0] {
            b'`' => {
                let end = length_while(1, &|b| b != b'`' && b != b'\n');
                (Kind::Quoted, (at + end + 1).min(self.source.len()))
            }
            b'\'' => {
                let escape = usize::from(self.byte(at + 1) == b'\\');
                let end = length_while(1 + 2 * escape, &|b| b != b'\'' && b != b'\n');
                if self.byte(at + end) == b'\'' {
                    (Kind::Literal, at + end + 1)
                } else {
                    (Kind::Symbol(b'\''), at + 1)
                }
            }
            first if first.is_ascii_digit() => {
                let mut end = length_while(0, &continues_word);
                while self.byte(at + end) == b'.' && self.byte(at + end + 1).is_ascii_digit() {
                    end = length_while(end + 1, &continues_word);
                }
                (Kind::Literal, at + end)
            }
            first if starts_word(first) => (Kind::Word, at + length_while(0, &continues_word)),
            symbol => (Kind::Symbol(symbol), at + 1),
        }
    }

    fn rewrite_code(&mut self, code: &Code<'_>) {
        let mut levels = vec![Level {
            block: Block::File,
            declared: Declared::Nothing,
        }];
        let mut has_statement = false;
        for i in 0..code.tokens.len() {
            let level = levels.last_mut().expect("the file is never left");
            match code.tokens[i].kind {
                Kind::Word => {
                    self.rewrite_word(code, i, level);
                    if let Some(declared) = code.declared_at(i, level.declared) {
                        level.declared = declared;
                    }
                }
                Kind::Symbol(symbol) => {
                    self.rewrite_symbol(code, i, symbol, level);
                    match symbol {
                        b'(' | b'[' => levels.push(Level {
                            block: Block::Other,
                            declared: Declared::Nothing,
                        }),
                        b'{' => {
                            let block = code.block_opened_at(i, level);
                            if block == Block::Class {
                                level.declared = Declared::Nothing;
                            }
                            levels.push(Level {
                                block,
                                declared: Declared::Nothing,
                            });
                        }
                        b')' | b']' | b'}' if levels.len() > 1 => {
                            levels.pop();
                        }
                        _ => {}
                    }
                }
                Kind::Quoted | Kind::Literal => {}
            }
            // An import may follow the first statements of a script.
            if levels.len() == 1 && code.tokens[i].starts_line {
                if code.word(i) == "import" && has_statement {
                    let last = (i + 1..code.tokens.len())
                        .take_while(|next| !code.tokens[*next].starts_line)
                        .last()
                        .unwrap_or(i);
                    self.blank(code.tokens[i].start, code.tokens[last].end);
                }
                has_statement |= !matches!(code.word(i), "" | "import" | "package");
            }
        }
    }

    fn rewrite_word(&mut self, code: &Code<'_>, i: usize, level: &Level) {
        let token = code.tokens[i];
        let word = code.word(i);
        if word == "context" && code.is(i + 1, b'(') {
            self.rewrite_context(code, i, level);
        } else if word == "suspend" && code.word(i + 1) == "fun" && code.is(i + 2, b'(') {
            // An anonymous function.
            self.blank(token.start, token.end);
        } else if word == "if" && level.block == Block::When && code.is_guard(i) {
            // `is A if a.b ->`: two conditions; `else if a ->`: one.
            if code.word(i.wrapping_sub(1)) == "else" {
                self.blank(code.tokens[i - 1].start, token.end);
            } else {
                self.blank(token.start, token.end);
                self.text[token.start] = b',';
            }
        } else if word == "constructor" && level.declared == Declared::Type {
            self.rewrite_constructor(code, i, level);
        } else if word == "by" && level.declared == Declared::Type {
            self.rewrite_delegate(code, i);
        } else if word == "field" && level.block == Block::Class {
            self.rewrite_backing_field(code, i);
        } else if word == "if" && level.block != Block::When && code.starts_statement(i) {
            // `if (a) for (b in c) d()`: two statements.
            let close = code.after(i + 1) - 1;
            if code.is(close, b')') && code.is_loop(close + 1) {
                self.blank(token.start, token.end);
                if code.on_line(close + 1) {
                    self.separate(code.tokens[close].end);
                }
            }
        } else if word == "else" && level.block != Block::When && code.is_loop(i + 1) {
            self.blank(token.start, token.end);
            self.text[token.start] = b';';
        } else if code.is_name(i, level) {
            self.text[token.start] = b'_';
        } else if word == "suspend" {
            self.unwrap_function_type(code, i + 1);
        }
        if code.begins_declaration_on_line(i, level) {
            self.separate(code.tokens[i - 1].end);
        }
        // `if (a) b(); else c()`, `else` being no entry of a `when`
        if word == "else" && code.is(i.wrapping_sub(1), b';') && !code.is_arrow(i + 1) {
            self.blank(code.tokens[i - 1].start, code.tokens[i - 1].end);
        }
    }

    /// `val a: B<C>` and, on the next line, `field: D<C> = d()`: the type of
    /// the property and its initializer.
    fn rewrite_backing_field(&mut self, code: &Code<'_>, field: usize) {
        if !code.starts_statement(field) {
            return;
        }
        let mut equals = field + 1;
        if code.is(equals, b':') {
            while code.on_line(equals) && !code.is(equals, b'=') {
                equals = code.after(equals);
            }
        }
        if code.is(equals, b'=') && !code.is(equals + 1, b'=') {
            self.blank(code.tokens[field].start, code.tokens[equals].start);
        }
    }

    /// `class A : B by c() { … }`: the body would be read as a lambda given to
    /// the delegate. It is written as the argument of a constructor:
    /// `class A : B (  c()){ … }`.
    fn rewrite_delegate(&mut self, code: &Code<'_>, by: usize) {
        let mut next = by + 1;
        // The body of an object is no lambda.
        if code.word(next) == "object" {
            return;
        }
        while next < code.tokens.len() && !code.is(next, b'{') {
            let is_end =
                b",;})".iter().any(|end| code.is(next, *end)) || code.word(next) == "where";
            let is_other = code.is_word(next) && code.starts_statement(next) && next > by + 1;
            if is_end || is_other {
                return;
            }
            next = code.after(next);
        }
        if next >= code.tokens.len() || next == by + 1 {
            return;
        }
        self.blank(code.tokens[by].start, code.tokens[by].end);
        self.text[code.tokens[by].start] = b'(';
        self.write_after(code.tokens[next - 1].end, b')');
    }

    fn rewrite_symbol(&mut self, code: &Code<'_>, i: usize, symbol: u8, level: &Level) {
        let token = code.tokens[i];
        match symbol {
            b'}' if level.block == Block::Class && !token.starts_line => {
                let last = i.wrapping_sub(1);
                if !(code.is(last, b'{') || code.is(last, b';') || code.is(last, b',')) {
                    self.separate(code.at(last).end);
                }
            }
            b'@' => self.rewrite_annotation(code, i, level),
            b'<' => {
                if let Some(end) = code.misread_type_arguments(i, level) {
                    self.blank(token.start, code.tokens[end].end);
                }
            }
            // An empty array has no elements, which the grammar wants.
            b'[' if code.is(i + 1, b']') && !code.ends_value(i.wrapping_sub(1)) => {
                let end = code.tokens[i + 1];
                if !end.starts_line {
                    self.text[token.start] = b'"';
                    self.text[end.start] = b'"';
                }
            }
            // `{ (action)(event) }`: no parameters of the lambda.
            b'(' if code.is(i.wrapping_sub(1), b'{')
                && code.is_word(i + 1)
                && code.is(i + 2, b')')
                && !code.is_arrow(i + 3)
                && !code.is(i + 3, b',')
                && !code.is(i + 3, b':') =>
            {
                self.blank(token.start, token.end);
                self.blank(code.tokens[i + 2].start, code.tokens[i + 2].end);
            }
            // `::start.invoke()` on a line of its own.
            b':' if token.starts_line
                && code.is(i + 1, b':')
                && code.ends_value(i.wrapping_sub(1))
                && matches!(self.source[token.start - 1], b' ' | b'\t') =>
            {
                self.text[token.start - 1] = b';';
            }
            // `!a.b()` is read as `(!a).b()`, and `!c()` as a call of `!c`.
            b'!' | b'-' | b'+' if code.is_prefix(i) => self.blank(token.start, token.end),
            // `String?::length`
            b'?' if code.is(i + 1, b':') && code.is(i + 2, b':') => {
                self.blank(token.start, token.end);
            }
            // `var size = 0; private set`
            b';' if level.block != Block::Other
                && code.on_line(i + 1)
                && code.accessor_after_modifiers(i + 1).is_some() =>
            {
                self.blank(token.start, token.end);
            }
            _ => {}
        }
    }

    /// Writes the semicolon the grammar wants after what ends at `at`.
    fn separate(&mut self, at: usize) {
        self.write_after(at, b';');
    }

    /// Writes `byte` in the space after what ends at `at`.
    fn write_after(&mut self, at: usize, byte: u8) {
        if matches!(self.byte(at), b' ' | b'\t') {
            self.text[at] = byte;
        } else {
            self.missing_spaces.push(at);
        }
    }

    /// `context(a: A, b: B)` before a declaration or in a type, as an
    /// annotation with the types as its type arguments: `@ontext<A, B>`.
    fn rewrite_context(&mut self, code: &Code<'_>, i: usize, level: &Level) {
        let open = i + 1;
        let close = code.partners[open];
        if close == usize::MAX || close == open + 1 || !code.is_context(i, close, level) {
            return;
        }
        self.text[code.tokens[i].start] = b'@';
        self.text[code.tokens[open].start] = b'<';
        self.text[code.tokens[close].start] = b'>';
        let mut parameter = open + 1;
        while parameter < close {
            if code.is(parameter + 1, b':') {
                self.blank(code.tokens[parameter].start, code.tokens[parameter + 1].end);
            }
            while parameter < close && !code.is(parameter, b',') {
                parameter = code.after(parameter);
            }
            parameter += 1;
        }
        if code.is(close - 1, b',') {
            self.blank(code.tokens[close - 1].start, code.tokens[close - 1].end);
        }
    }

    /// A primary constructor written on a line below its class, which the
    /// scanner takes for a statement of its own unless `constructor` follows
    /// at once or after an annotation without arguments: the others and the
    /// modifiers go. Within another class, a comment before it is needed too.
    fn rewrite_constructor(&mut self, code: &Code<'_>, i: usize, level: &Level) {
        let Some(first) = code.first_modifier_before(i) else {
            return;
        };
        if (first..i + usize::from(first == i)).all(|at| code.on_line(at)) {
            return;
        }
        let mut annotation_end = None;
        let mut at = first;
        while at < i {
            let next = if code.is(at, b'@') {
                code.after_annotation(at)
            } else {
                at + 1
            };
            let mut from = code.tokens[at].start;
            if code.is(at, b'@') && annotation_end.is_none() {
                from = code.at(code.annotation_name_end(at) - 1).end;
                annotation_end = Some(from);
            }
            self.blank(from, code.at(next - 1).end);
            at = next;
        }
        let end = code.tokens[i].start;
        if annotation_end.is_none()
            && level.block == Block::Class
            && matches!(self.text[..end], [.., b' ', b' ', b' ', b' '])
        {
            self.text[end - 4..end].copy_from_slice(b"/**/");
        }
    }

    /// `(() -> Unit)` after an annotation or `suspend`, without the brackets,
    /// which the grammar takes for arguments.
    fn unwrap_function_type(&mut self, code: &Code<'_>, open: usize) {
        if !code.is(open, b'(') {
            return;
        }
        let close = code.partners[open];
        if close == usize::MAX || code.is(close + 1, b'?') || code.is_arrow(close + 1) {
            return;
        }
        if code.has_arrow_between(open, close) {
            self.blank(code.tokens[open].start, code.tokens[open].end);
            self.blank(code.tokens[close].start, code.tokens[close].end);
        }
    }

    fn rewrite_annotation(&mut self, code: &Code<'_>, i: usize, level: &Level) {
        let name_end = code.annotation_name_end(i);
        // `@Composable (() -> Unit)`: no arguments follow a space.
        if code.at(name_end).start > code.at(name_end.wrapping_sub(1)).end {
            self.unwrap_function_type(code, name_end);
        }
        // `@file:JvmMultifileClass @file:JvmName("Flows")`
        if code.word(i + 1) == "file" && code.on_line(i) && level.block == Block::File && i > 0 {
            self.separate(code.tokens[i - 1].end);
        }
        // An annotated accessor after an expression: the annotation would be
        // that of a lambda.
        let end = code.after_annotation(i);
        if level.declared == Declared::Member
            && level.block != Block::Other
            && code.accessor_after_modifiers(i).is_some()
            && code.is_misread_before_accessor(i, end)
        {
            self.blank(code.tokens[i].start, code.at(end - 1).end);
        }
    }
}

fn starts_word(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || !byte.is_ascii()
}

fn continues_word(byte: u8) -> bool {
    starts_word(byte) || byte.is_ascii_digit()
}

/// The tokens of the file or of a template.
struct Code<'a> {
    source: &'a [u8],
    tokens: &'a [Token],
    /// The bracket that closes each open one, and the reverse; `usize::MAX`
    /// for one alone and for any other token.
    partners: Vec<usize>,
}

impl<'a> Code<'a> {
    fn new(source: &'a [u8], tokens: &'a [Token]) -> Self {
        let mut partners = vec![usize::MAX; tokens.len()];
        let mut open: Vec<(usize, u8)> = Vec::new();
        for (i, token) in tokens.iter().enumerate() {
            match token.kind {
                Kind::Symbol(b'(') => open.push((i, b')')),
                Kind::Symbol(b'[') => open.push((i, b']')),
                Kind::Symbol(b'{') => open.push((i, b'}')),
                Kind::Symbol(close @ (b')' | b']' | b'}')) => {
                    if let Some((partner, _)) = open.pop_if(|(_, expected)| *expected == close) {
                        partners[partner] = i;
                        partners[i] = partner;
                    }
                }
                _ => {}
            }
        }
        Self {
            source,
            tokens,
            partners,
        }
    }

    fn at(&self, i: usize) -> Token {
        self.tokens.get(i).copied().unwrap_or(NOTHING)
    }

    fn is(&self, i: usize, symbol: u8) -> bool {
        self.at(i).kind == Kind::Symbol(symbol)
    }

    /// The keyword or name at `i`, else an empty text.
    fn word(&self, i: usize) -> &'a str {
        let token = self.at(i);
        if token.kind != Kind::Word {
            return "";
        }
        std::str::from_utf8(&self.source[token.start..token.end]).unwrap_or_default()
    }

    fn is_word(&self, i: usize) -> bool {
        matches!(self.at(i).kind, Kind::Word | Kind::Quoted)
    }

    fn is_arrow(&self, i: usize) -> bool {
        self.is(i, b'-') && self.is(i + 1, b'>')
    }

    fn is_loop(&self, i: usize) -> bool {
        matches!(self.word(i), "for" | "while" | "do")
    }

    /// Whether the token at `i` is on the line of the one before it.
    fn on_line(&self, i: usize) -> bool {
        !self.at(i).starts_line
    }

    /// What follows the token at `i`, or the brackets it opens.
    fn after(&self, i: usize) -> usize {
        match self.partners.get(i) {
            Some(close) if *close != usize::MAX && *close > i => close + 1,
            _ => i + 1,
        }
    }

    /// Whether a value may end with the token at `i`, so that what follows is
    /// an operator or an argument of it.
    fn ends_value(&self, i: usize) -> bool {
        match self.at(i).kind {
            Kind::Word => !matches!(self.word(i), "return" | "in" | "else" | "to"),
            Kind::Quoted | Kind::Literal => true,
            Kind::Symbol(symbol) => matches!(symbol, b')' | b']' | b'}'),
        }
    }

    /// Whether the symbol at `i`, one of `!`, `-` and `+`, is an operator, or a
    /// part of one, before a name: that of `!a`, not of `a!!`, `a - b`,
    /// `a !in b`.
    fn is_prefix(&self, i: usize) -> bool {
        let adjoins = |j: usize| self.at(j).end == self.at(j + 1).start;
        let same = |j: usize| self.at(j).kind == self.at(i).kind;
        let mut last = i;
        while same(last + 1) && adjoins(last) {
            last += 1;
        }
        let is_name = self.is_word(last + 1) && self.on_line(last + 1);
        if !is_name || matches!(self.word(last + 1), "in" | "is" | "as") {
            return false;
        }
        let mut first = i;
        while first > 0 && same(first - 1) && adjoins(first - 1) {
            first -= 1;
        }
        let Some(before) = first.checked_sub(1) else {
            return true;
        };
        // After `a!!` and `a++`.
        let is_postfix = before > 0
            && matches!(self.at(before).kind, Kind::Symbol(b'!' | b'-' | b'+'))
            && self.at(before).kind == self.at(before - 1).kind
            && before.checked_sub(2).is_some_and(|it| self.ends_value(it));
        let after_value = self.ends_value(before) || is_postfix;
        match self.at(i).kind {
            // Nothing else follows a value: `a and !b()`.
            Kind::Symbol(b'!') => !(after_value && adjoins(before)),
            // `(a as B<C> + d)`, but `{ a -> -b() }`
            _ => !after_value && (!self.is(before, b'>') || self.is_arrow(before.wrapping_sub(1))),
        }
    }

    /// What the keyword at `i` declares after `last`, if it does.
    fn declared_at(&self, i: usize, last: Declared) -> Option<Declared> {
        match self.word(i) {
            // `User::class`, `class User private constructor(…)`
            "class" if self.is(i.wrapping_sub(1), b':') => None,
            "constructor" if last == Declared::Type => None,
            "class" | "interface" | "object" => Some(Declared::Type),
            "fun" | "val" | "var" | "init" | "constructor" | "typealias" => Some(Declared::Member),
            _ => None,
        }
    }

    fn block_opened_at(&self, open: usize, level: &Level) -> Block {
        let mut before = open.wrapping_sub(1);
        if self.is(before, b')') {
            before = self.partners[before].wrapping_sub(1);
        }
        if self.word(before) == "when" {
            Block::When
        } else if level.declared == Declared::Type
            || (level.block == Block::Class && level.declared == Declared::Nothing)
        {
            // Without a declaration, that of an enum entry.
            Block::Class
        } else {
            Block::Other
        }
    }

    /// Whether the word at `i` is a name the grammar takes for a keyword.
    fn is_name(&self, i: usize, level: &Level) -> bool {
        let word = self.word(i);
        let previous = i.wrapping_sub(1);
        // A member, or what an annotation is on (`@get:Inject`).
        if self.is(previous, b'.') || self.is(previous, b'@') {
            return false;
        }
        let letters = word
            .find(|c: char| !c.is_ascii_alphabetic())
            .map(|end| &word[..end]);
        if letters.is_some_and(|letters| SCANNED.contains(&letters)) {
            return true;
        }
        let next = i + 1;
        match word {
            "get" | "set" => match level.block {
                Block::Other | Block::When => true,
                Block::Class | Block::File => {
                    self.word(previous) != "fun" && !self.is(previous, b':') && !self.is_accessor(i)
                }
            },
            "constructor" => level.block == Block::Other && level.declared != Declared::Type,
            "instanceof" => true,
            "by" => {
                self.at(i).starts_line && !self.is_word(next) && self.at(next).kind != Kind::Literal
            }
            "where" => self.at(i).starts_line && !self.is_word(next) && !self.is(next, b'@'),
            "dynamic" => !self.is_dynamic_type(i),
            "suspend" => {
                let is_call = self.is(next, b'(')
                    && self.at(next).start == self.at(i).end
                    && !self.is_function_type(next)
                    && !self.is(self.after(next), b'.');
                let is_modifier = self.is(next, b'@')
                    || self.is(next, b'(')
                    || self.is_receiver_type(next)
                    || (self.begins_declaration(next) && self.starts_statement(i));
                is_call || !is_modifier
            }
            _ if PARAMETER_MODIFIERS.contains(&word) => {
                !(self.is_word(next) || self.is(next, b'@'))
            }
            _ => MODIFIERS.contains(&word) && !self.begins_declaration(next),
        }
    }

    /// Whether `dynamic` at `i` is the type of Kotlin/JS.
    fn is_dynamic_type(&self, i: usize) -> bool {
        let previous = i.wrapping_sub(1);
        let next = self.at(i + 1);
        match self.at(previous).kind {
            Kind::Symbol(b':' | b'<') => true,
            // `() -> dynamic`, not `else -> dynamic++`.
            Kind::Symbol(b'>') => {
                next.starts_line
                    || matches!(
                        next.kind,
                        Kind::Symbol(b',' | b')' | b'>' | b'=' | b'{' | b'?')
                    )
            }
            Kind::Symbol(b',') if self.is(i + 1, b'>') => true,
            Kind::Symbol(b',' | b'(') => {
                let mut close = i + 1;
                while close < self.tokens.len() && !self.is(close, b')') {
                    close = self.after(close);
                }
                self.is_arrow(close + 1)
            }
            Kind::Word => matches!(self.word(previous), "as" | "is"),
            _ => false,
        }
    }

    /// Whether a function type is written from `open` on, in brackets or not:
    /// `() -> Unit`, `(() -> Unit)`.
    fn is_function_type(&self, open: usize) -> bool {
        let Some(close) = self
            .partners
            .get(open)
            .filter(|close| **close != usize::MAX)
        else {
            return false;
        };
        self.is(open, b'(') && (self.is_arrow(close + 1) || self.has_arrow_between(open, *close))
    }

    /// Whether the type of the receiver of a function type is written from `i`
    /// on: `User.() -> Unit`.
    fn is_receiver_type(&self, mut i: usize) -> bool {
        if self.word(i) == "context" {
            return self.is(i + 1, b'(');
        }
        while self.is_word(i) {
            i = self.after_type_arguments(i + 1);
            if self.is(i, b'?') {
                i += 1;
            }
            if !self.is(i, b'.') {
                return false;
            }
            i += 1;
        }
        self.is(i, b'(')
    }

    fn has_arrow_between(&self, open: usize, close: usize) -> bool {
        let mut inside = open + 1;
        while inside < close {
            if self.is_arrow(inside) {
                return true;
            }
            inside = self.after(inside);
        }
        false
    }

    /// Whether a declaration is written from `i` on: its keyword, or the
    /// modifiers and annotations before it.
    fn begins_declaration(&self, mut i: usize) -> bool {
        loop {
            let word = self.word(i);
            match word {
                "class" | "interface" | "object" | "fun" | "val" | "var" | "typealias"
                | "constructor" => return true,
                "get" | "set" => return self.is_accessor(i),
                "context" => return self.is(i + 1, b'('),
                _ if MODIFIERS.contains(&word) => i += 1,
                _ => return self.is(i, b'@'),
            }
        }
    }

    /// Whether `get` or `set` at `i` is written as an accessor: alone, `get()`
    /// or `set(value)`.
    fn is_accessor(&self, i: usize) -> bool {
        let open = i + 1;
        if !self.is(open, b'(') {
            return self.at(open).starts_line || self.is(open, b'}') || self.is(open, b';');
        }
        let close = self.partners[open];
        if self.word(i) == "get" {
            return close == open + 1;
        }
        let mut name = open + 1;
        while self.is(name, b'@') {
            name = self.after_annotation(name);
        }
        self.is_word(name)
            && (close == name + 1
                || self.is(name + 1, b':')
                || (self.is(name + 1, b',') && close == name + 2))
    }

    /// The accessor after the modifiers and annotations from `i` on.
    fn accessor_after_modifiers(&self, mut i: usize) -> Option<usize> {
        loop {
            if self.is(i, b'@') {
                i = self.after_annotation(i);
            } else if matches!(self.word(i), "get" | "set") {
                return self.is_accessor(i).then_some(i);
            } else if MODIFIERS.contains(&self.word(i)) {
                i += 1;
            } else {
                return None;
            }
        }
    }

    /// The end of the name of the annotation at `at`, arguments aside:
    /// `@field:javax.inject.Inject`, `@Cached<User>`.
    fn annotation_name_end(&self, at: usize) -> usize {
        let mut i = at + 1;
        if self.is_word(i) && self.is(i + 1, b':') {
            i += 2;
        }
        if self.is(i, b'[') {
            return self.after(i);
        }
        while self.is_word(i) && self.is(i + 1, b'.') {
            i += 2;
        }
        self.after_type_arguments(i + 1)
    }

    /// What follows the type arguments written from `i` on, `i` without any.
    fn after_type_arguments(&self, mut i: usize) -> usize {
        let mut depth = 0;
        while i < self.tokens.len() {
            match self.at(i).kind {
                Kind::Symbol(b'<') => depth += 1,
                Kind::Symbol(b'>') if depth > 0 && !self.is(i - 1, b'-') => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return i + usize::from(self.is(i, b'>'));
            }
            i += 1;
        }
        i
    }

    /// The `>` ending the type arguments that `<` at `i` starts, when they are
    /// those of a call the grammar takes for two comparisons:
    /// `decode<User>(text)`, `assertFailsWith<Error> { … }`. Type arguments
    /// written as no expression is (`List<User>`, `User?`) are known.
    fn misread_type_arguments(&self, i: usize, level: &Level) -> Option<usize> {
        let name = i.checked_sub(1)?;
        let is_beside = |i: usize| self.at(i).start == self.at(i.wrapping_sub(1)).end;
        // `class Page<T>(…) : Base<T>(…)`
        if !self.is_word(name) || !is_beside(i) || level.declared == Declared::Type {
            return None;
        }
        let mut first = name;
        while first >= 2 && self.is(first - 1, b'.') && self.is_word(first - 2) {
            first -= 2;
        }
        let before = first.wrapping_sub(1);
        // `@Cached<User>(1)`, `@field:Cached<User>(1)`
        if self.is(before, b'@') || self.is(before, b':') && self.is(before.wrapping_sub(2), b'@') {
            return None;
        }
        let end = (i + 1..self.tokens.len())
            .find(|&at| !(self.is_word(at) || self.is(at, b'.') || self.is(at, b',')))?;
        let is_name = |at: usize| self.is_word(at) && !self.is_word(at + 1);
        let is_plain = end > i + 1 && (i + 1..end).all(|at| !self.is_word(at) || is_name(at));
        let is_called = self.is(end + 1, b'(') && is_beside(end + 1)
            || self.is(end + 1, b'{') && self.on_line(end + 1);
        (self.is(end, b'>') && is_plain && is_called).then_some(end)
    }

    /// What follows the annotation at `at` and its arguments, which no space
    /// precedes.
    fn after_annotation(&self, at: usize) -> usize {
        let end = self.annotation_name_end(at);
        if self.is(end, b'(') && self.at(end).start == self.at(end - 1).end {
            self.after(end)
        } else {
            end
        }
    }

    /// Whether no bracket is open around each token.
    fn is_of_file(&self) -> Vec<bool> {
        let mut is_of_file = vec![false; self.tokens.len()];
        let mut at = 0;
        while at < self.tokens.len() {
            is_of_file[at] = true;
            at = self.after(at);
        }
        is_of_file
    }

    /// Whether what is between the brackets `open` and `close` may be read as
    /// a value: neither several arguments nor one given by its name are.
    fn is_value(&self, open: usize, close: usize) -> bool {
        let mut inside = open + 1;
        while inside < close {
            if self.is(inside, b',') || self.is(inside, b'=') {
                return false;
            }
            inside = self.after(inside);
        }
        close > open + 1
    }

    /// The annotations from `first` on of an expression the grammar ends at
    /// byte `end`, when they are those of a declaration or of a loop, or the
    /// argument of one is read as a value.
    fn misread_annotations(&self, first: usize, end: usize, is_of_file: bool) -> Option<Hidden> {
        let mut annotations = Vec::new();
        let mut modifiers = Vec::new();
        let mut target = None;
        let mut has_value = false;
        let mut next = first;
        // Written as an annotation, which gives the types of its parameters.
        let has_context = self.word(first) == "context" && self.is(first + 1, b'(');
        if has_context {
            target = Some(first);
            next = self.after(first + 1);
        }
        loop {
            if self.is(next, b'@') {
                let after = self.after_annotation(next);
                let last = after - 1;
                has_value |=
                    self.is(last, b')') && self.is_value(self.partners[last].min(last), last);
                annotations.push(self.at(next).start..self.at(last).end);
                next = after;
            } else if MODIFIERS.contains(&self.word(next)) {
                target = target.or(Some(next));
                if has_context {
                    modifiers.push(self.at(next).start..self.at(next).end);
                }
                next += 1;
            } else {
                break;
            }
        }
        let last = annotations
            .iter()
            .chain(&modifiers)
            .map(|bytes| bytes.end)
            .max()?;
        let is_declaration = match self.word(next) {
            "class" | "interface" | "object" | "fun" | "typealias" => true,
            "val" | "var" => end > last || is_of_file,
            _ => false,
        };
        // `@Suppress("x")` on a line of its own, before a statement.
        let is_apart = end == last && self.starts_statement(first);
        let is_misread = is_declaration || self.is_loop(next) || has_value && !is_apart;
        is_misread.then(|| Hidden {
            target: self.at(target.unwrap_or(next)).start,
            annotations,
            modifiers,
        })
    }

    /// Whether the `if` at `i` is the guard of an entry of a `when`: between
    /// its condition and its arrow, on their line.
    fn is_guard(&self, i: usize) -> bool {
        let mut start = i;
        while !self.at(start).starts_line {
            let previous = start - 1;
            if self.is(previous, b'{') || self.is(previous, b';') {
                break;
            }
            if self.is(previous, b'>') && self.is_arrow(previous - 1) {
                return false;
            }
            start = self.partners[previous].min(previous);
        }
        if start == i {
            return false;
        }
        let mut after = i + 1;
        while after < self.tokens.len() {
            if self.is_arrow(after) {
                return true;
            }
            let goes_on = self.on_line(after)
                || [after, after - 1]
                    .iter()
                    .any(|at| self.is(*at, b'&') || self.is(*at, b'|'));
            if !goes_on || self.is(after, b'}') || self.is(after, b';') {
                return false;
            }
            after = self.after(after);
        }
        false
    }

    /// Whether `context(…)`, from `i` to `close`, gives the context parameters
    /// of what follows it, a declaration or a type.
    fn is_context(&self, i: usize, close: usize, level: &Level) -> bool {
        let previous = i.wrapping_sub(1);
        if self.is(previous, b':') || self.is(previous, b'<') || self.word(previous) == "suspend" {
            return self.is(close + 1, b'(') || self.is_word(close + 1);
        }
        if (self.is(previous, b'(') || self.is(previous, b'='))
            && self.is(close + 1, b'(')
            && self.is_function_type(close + 1)
        {
            return true;
        }
        self.begins_declaration(close + 1)
            && self.starts_statement(i)
            && (level.block != Block::Other || self.is(i + 3, b':'))
    }

    /// Whether a statement may start at `i`, annotations and modifiers aside.
    fn starts_statement(&self, i: usize) -> bool {
        let previous = i.wrapping_sub(1);
        let starts_line = self.at(i).starts_line;
        match self.at(previous).kind {
            Kind::Symbol(b'{' | b'}' | b';') => true,
            Kind::Symbol(symbol @ (b'+' | b'-')) => {
                starts_line && self.is(previous.wrapping_sub(1), symbol)
            }
            // `import kotlin.io.*`
            Kind::Symbol(b'*') => starts_line && self.is(previous.wrapping_sub(1), b'.'),
            Kind::Symbol(symbol) => starts_line && !b"=,([:&|.<%/".contains(&symbol),
            Kind::Word if MODIFIERS.contains(&self.word(previous)) => true,
            Kind::Word | Kind::Quoted | Kind::Literal => starts_line,
        }
    }

    /// Whether the declaration at `i` follows another member on its line.
    fn begins_declaration_on_line(&self, i: usize, level: &Level) -> bool {
        let previous = i.wrapping_sub(1);
        matches!(level.block, Block::Class | Block::File)
            && self.on_line(i)
            && self.is(previous, b'}')
            && self.begins_declaration(i)
            && self.accessor_after_modifiers(i).is_none()
    }

    /// The first of the modifiers and annotations before `constructor` at `i`,
    /// itself without any; none for one that is not that of a class.
    fn first_modifier_before(&self, i: usize) -> Option<usize> {
        let mut first = i;
        let mut before = i;
        while before > 0 {
            before -= 1;
            if self.partners[before] < before {
                before = self.partners[before];
            }
            if self.is(before, b'@') {
                first = before;
            } else if MODIFIERS.contains(&self.word(before)) && !self.is(before - 1, b'@') {
                first = first.min(before);
            } else if self.word(before) == "class" {
                return Some(first);
            }
        }
        None
    }

    /// Whether the grammar misreads the annotation from `i` to `end` before an
    /// accessor.
    fn is_misread_before_accessor(&self, i: usize, end: usize) -> bool {
        // Its arguments or a comment take several lines.
        let between = &self.source[self.at(end - 1).end..self.at(end).start];
        if (i + 1..end).any(|at| self.at(at).starts_line)
            || !between.iter().all(u8::is_ascii_whitespace)
        {
            return true;
        }
        // After the expression of a getter, or the name of a property without
        // a type.
        let previous = i.wrapping_sub(1);
        if self.is(previous, b'}') {
            return false;
        }
        if MODIFIERS.contains(&self.word(previous)) {
            return true;
        }
        let mut before = i;
        while before > 0 {
            before -= 1;
            if self.partners[before] < before {
                before = self.partners[before];
            }
            match self.word(before) {
                "get" | "set" if self.is_accessor(before) => return true,
                "val" | "var" => {
                    return !(before..i).any(|at| self.is(at, b':') || self.is(at, b'='));
                }
                _ => {}
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::parser::test_utils::parse_repo;

    /// The tree the grammar gives `text`.
    fn tree(text: &str) -> tree_sitter::Tree {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_kotlin_ng::LANGUAGE.into())
            .expect("the Kotlin grammar");
        parser.parse(text, None).expect("a tree")
    }

    fn has_error(text: &str) -> bool {
        tree(text).root_node().has_error()
    }

    /// Checks the text given for constructs the grammar does not know. When
    /// one of them parses as it is, a newer grammar knows it and its rule may
    /// go.
    fn check_unknown(cases: &[(&str, &str)]) {
        for (source, given) in cases {
            let source = format!("{source}\nclass End\n");
            assert!(has_error(&source), "known: {source}");
            assert_eq!(text_to_parse(&source), format!("{given}\nclass End\n"));
            assert!(!has_error(&text_to_parse(&source)), "unknown: {source}");
        }
    }

    #[test]
    fn what_the_grammar_does_not_know_is_written_otherwise() {
        check_unknown(&[
            // Members on the line of the brace that ends their class.
            ("class A { val x = 1 }", "class A { val x = 1;}"),
            ("object A {\n  fun f() {} }", "object A {\n  fun f() {};}"),
            (
                "class A { fun f() {} fun g() {} }",
                "class A { fun f() {};fun g() {};}",
            ),
            (
                "val a = b(object : B { val x = 1 })",
                "val a = b(object : B { val x = 1;})",
            ),
            // Names that are keywords elsewhere.
            ("fun f() {\n  open(1)\n}", "fun f() {\n  _pen(1)\n}"),
            (
                "fun f() {\n  a()\n  in1.b()\n}",
                "fun f() {\n  a()\n  _n1.b()\n}",
            ),
            (
                "fun f() {\n  val x: Int\n  set = 2\n}",
                "fun f() {\n  val x: Int\n  _et = 2\n}",
            ),
            ("val dynamic = 1", "val _ynamic = 1"),
            (
                "fun f() {\n  val a = b {\n  } get c.d\n}",
                "fun f() {\n  val a = b {\n  } _et c.d\n}",
            ),
            ("val a = suspend { b() }", "val a = _uspend { b() }"),
            ("val a = suspend fun() {}", "val a =         fun() {}"),
            // Context parameters.
            (
                "context(a: A, b: B<C>)\nfun f() {}",
                "@ontext<   A,    B<C>>\nfun f() {}",
            ),
            (
                "context(_: A, )\nval x: Int get() = 1",
                "@ontext<   A  >\nval x: Int get() = 1",
            ),
            (
                "typealias A = context(B) () -> D",
                "typealias A = @ontext<B> () -> D",
            ),
            // Strings with templates of several dollars, or ending in quotes.
            (r#"val a = $$"${b} $$c""#, r#"val a =   " {b}  $c""#),
            (
                r#"val a = d("""b "c""""", 0)"#,
                r#"val a = d("""b "c  """, 0)"#,
            ),
        ]);
    }

    #[test]
    fn a_statement_the_grammar_does_not_know_is_written_otherwise() {
        check_unknown(&[
            // The guards of a when.
            (
                "val a = when (b) {\n  is C if d -> 1\n  else if e -> 2\n  else -> 3\n}",
                "val a = when (b) {\n  is C ,  d -> 1\n          e -> 2\n  else -> 3\n}",
            ),
            (
                "val a = when (b) { is C if d(e) -> if (g) h; else -> 3 }",
                "val a = when (b) { is C ,  d(e) -> if (g) h; else -> 3 }",
            ),
            // Types and references.
            ("fun f(a: @B (() -> C)) {}", "fun f(a: @B  () -> C ) {}"),
            (
                "val a: suspend ((B) -> C) = d",
                "val a: suspend  (B) -> C  = d",
            ),
            ("val a = String?::length", "val a = String ::length"),
            // Accessors and constructors.
            (
                "class A {\n  var x: Int\n    get() = y\n    @B set(z) {}\n}",
                "class A {\n  var x: Int\n    get() = y\n       set(z) {}\n}",
            ),
            (
                "class A {\n  var x = 1; private set\n}",
                "class A {\n  var x = 1  private set\n}",
            ),
            (
                "class A\nactual constructor(x: Int)",
                "class A\n       constructor(x: Int)",
            ),
            (
                "class A {\n  class B\n  private constructor() : C()\n}",
                "class A {\n  class B\n      /**/constructor() : C()\n}",
            ),
            (
                "class A\n@B(1)\n@C\ninternal constructor()",
                "class A\n@B   \n  \n         constructor()",
            ),
            (
                "class A {\n  val x: List<B>\n    field = c<B>()\n}",
                "class A {\n  val x: List<B>\n          = c   ()\n}",
            ),
            // The branches of an if.
            (
                "fun f() {\n  if (a) for (b in c) d()\n}",
                "fun f() {\n     (a);for (b in c) d()\n}",
            ),
            (
                "fun f() {\n  if (a) b() else for (c in d) e()\n}",
                "fun f() {\n  if (a) b() ;    for (c in d) e()\n}",
            ),
            (
                "fun f() {\n  if (a) b(); else c()\n}",
                "fun f() {\n  if (a) b()  else c()\n}",
            ),
            // The others.
            (
                "annotation class A(val x: Array<B> = [])",
                "annotation class A(val x: Array<B> = \"\")",
            ),
            ("val a = b { (c)(d) }", "val a = b {  c (d) }"),
            (
                "fun f() {\n  fun b() {}\n  ::b.c()\n}",
                "fun f() {\n  fun b() {}\n ;::b.c()\n}",
            ),
            (
                "plugins {}\nimport a.b\nval c = 1",
                "plugins {}\n          \nval c = 1",
            ),
            (
                "@file:JvmName(\"A\") @file:B\npackage a",
                "@file:JvmName(\"A\");@file:B\npackage a",
            ),
        ]);
    }

    /// The text given for what the grammar takes for something else, without an
    /// error. When both have one tree, a newer grammar reads them as they are
    /// and the rule may go.
    #[test]
    fn what_the_grammar_misreads_is_written_otherwise() {
        for (source, given) in [
            // The body of the class was the last argument of `c`.
            (
                "class A : B by c() {\n  fun d() {}\n}",
                "class A : B (  c()){\n  fun d() {}\n}",
            ),
            // Two comparisons.
            ("val a = b<C>(d)", "val a = b   (d)"),
            (
                "fun f() {\n  b<C, D> { e() }\n}",
                "fun f() {\n  b       { e() }\n}",
            ),
            // Calls of `!b`, on `-b` and on `!!b`.
            ("val a = !b(c)", "val a =  b(c)"),
            ("val a = c + -b.d()", "val a = c +  b.d()"),
            ("val a = { c: D -> -b(c) }", "val a = { c: D ->  b(c) }"),
            ("val a = c and !!b.d()", "val a = c and   b.d()"),
            (
                "fun f() {\n  if (!b { c }) return\n  a\n  !b(d)\n}",
                "fun f() {\n  if ( b { c }) return\n  a\n   b(d)\n}",
            ),
        ] {
            let source = format!("{source}\nclass End\n");
            assert_eq!(text_to_parse(&source), format!("{given}\nclass End\n"));
            let trees = [source.clone(), text_to_parse(&source).into_owned()].map(|text| {
                assert!(!has_error(&text), "{text}");
                tree(&text).root_node().to_sexp()
            });
            assert_ne!(trees[0], trees[1], "known: {source}");
        }
    }

    /// Everything the grammar knows is given as it is written.
    #[test]
    fn what_the_grammar_knows_is_given_as_written() {
        for source in [
            "open class A {\n  protected open val x = 1\n  inner class B\n}",
            "enum class A(val x: Int) {\n  B(1),\n  C(2) {\n    fun f() = 1\n  };\n\n  abstract fun f(): Int\n}",
            "data object A\nvalue class B(val x: Int)\nfun interface C {\n  fun f()\n}",
            "class A @Inject constructor(private val x: Int) : B by C(), D",
            "class A\n@Inject\nconstructor(x: Int)",
            "class A {\n  var x: Int = 1\n    private set\n  val y get() = 1\n  val z by lazy { 1 }\n}",
            "class A {\n  val x: Int\n    @B get() = 1\n  operator fun get(i: Int) = 1\n}",
            "fun <T> f(vararg a: Int, noinline b: suspend () -> Unit, c: suspend A.(Int) -> T) where T : A {}",
            "suspend inline fun <reified T> f() = a.b { c -> c.d }",
            "fun f(a: @B (() -> C)?, b: @B () -> C, c: (dynamic) -> Unit): dynamic = d",
            "val a = when (b) {\n  is C -> if (d) e else g\n  in h -> if (i) j\n  else -> k\n}",
            r#"val a = "$b ${c.d("e ${f { g }}")} \$h '{'" + '"' + '{' + """i "$j" }""""#,
            "/* { /* \" */ ' */\nval a = b // {\n  ?.c(::d)?.e!!",
            "val a = b { (c, d), e -> c }\nval f = b { (c) -> c }",
            "import a.context\nval a = context(1)\nval b = c.open(2)[3]",
            "val a = b - c.d() + e!!.f() - g++ + h\nval i = j !in k && l !is M && n != o && -1 < 2",
            "val a = (b as C<D> + e.f())\nval g = h(i\n    + j.k()\n    - l())",
            "fun f() {\n  a!!\n  b--\n  c()\n  when (d) {\n    !in e -> !(g(h))\n  }\n}",
            "@file:JvmName(\"A\")\n\npackage a.open.data\n\nimport a.value\nimport a.get as set",
        ] {
            let source = format!("{source}\n");
            assert!(!has_error(&source), "{source}");
            assert_eq!(text_to_parse(&source), source);
        }
    }

    /// Code that does not close what it opens is no reason to fail.
    #[test]
    fn any_text_is_given_with_its_length() {
        let source = r#"class A { fun f() { "${b { "$$c" } }" }
            @B(é) 'x """${d}""""" $$"$${e}" context(a: B) suspend (c)) }"#;
        let bounds: Vec<usize> = (0..=source.len())
            .filter(|at| source.is_char_boundary(*at))
            .collect();
        for from in &bounds {
            for to in bounds.iter().filter(|to| *to >= from) {
                let part = &source[*from..*to];
                assert_eq!(text_to_parse(part).len(), part.len(), "{part}");
            }
        }
    }

    /// A brace right after the member before it is set apart.
    #[test]
    fn a_class_may_end_right_after_a_member() {
        for (source, text) in [
            ("class A {fun f() {g()}}", "class A {fun f() {g()} }\n"),
            ("object A {val x = 1}\n", "object A {val x = 1 }\n"),
            (
                "class A {class B {val x = 1}}\n",
                "class A {class B {val x = 1 } }\n",
            ),
            ("fun f() {g {h()}}\n", "fun f() {g {h()}}\n"),
        ] {
            assert_eq!(file_text(source.to_string()), text);
            assert!(!has_error(&text_to_parse(text)), "{text}");
        }
    }

    /// The members around such constructs keep their class, and their text is
    /// that of the source.
    #[test]
    fn members_keep_their_class() {
        let source = r#"package qa

class Page(private val store: Store) {
    private var size = 0; private set

    context(tx: Transaction)
    fun save(names: Array<String> = []) {
        val in1 = open("a")
        in1.close()
        store.where($$"${name}", suspend { tx.commit() })
    }

    companion object { const val LIMIT = 1 }

    fun last() {}
}
"#;
        let mut entities = parse_repo(&[("qa/Page.kt", source)]);
        entities.retain(|entity| entity.name != "<module>");
        entities.sort_by_key(|entity| entity.start_line);
        let entities: Vec<String> = entities
            .into_iter()
            .map(|entity| {
                let signature = entity.signature.unwrap_or_default();
                format!("{} {}{signature}", entity.start_line, entity.fqn)
            })
            .collect();
        assert_eq!(
            entities,
            [
                "3 qa.Page",
                "4 qa.Page.size",
                "7 qa.Page.save(names: Array<String> = [])",
                "13 qa.Page.LIMIT",
                "15 qa.Page.last()",
            ]
        );
    }
}
