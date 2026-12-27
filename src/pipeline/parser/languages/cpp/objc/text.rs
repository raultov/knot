//! Objective-C written as C++.
//!
//! The C++ grammar reads what Objective-C shares with C++, and the rest once
//! it is written another way, on the same bytes: the positions of the tree are
//! those of the source, which every name is read from.
//!
//! | Objective-C | C++ |
//! |---|---|
//! | `@interface Motor : Base <P>` … `@end` | `class Motor : Base , P {` … `};` |
//! | `@implementation Motor` … `@end` | `class {` … `};` |
//! | `- (void)go:(int)a to:(int)b {` | `void go (int a, int b) {` |
//! | `[motor go:1 to:2]` | `motor (1 , 2)` |
//! | `^(int a) { … }` | `[](int a) { … }` |
//! | `self`, `@"text"`, `for (id a in b)` | `this`, `"text"`, `for (id a : b)` |

use std::ops::Range;

use super::super::conditionals::Branches;
use super::super::tokens::{Code, Directive, Token, is_word_byte, word_of};
use super::messages::{Message, Method, Part, Tokens};

/// The words telling of a type what C++ has no use for.
const QUALIFIERS: [&str; 24] = [
    "IBInspectable",
    "IBOutlet",
    "NS_NOESCAPE",
    "_Nonnull",
    "_Null_unspecified",
    "_Nullable",
    "_Nullable_result",
    "__autoreleasing",
    "__block",
    "__bridge",
    "__bridge_retained",
    "__bridge_transfer",
    "__contravariant",
    "__covariant",
    "__kindof",
    "__nonnull",
    "__null_unspecified",
    "__nullable",
    "__strong",
    "__unsafe_unretained",
    "__unused",
    "__weak",
    "_Noescape",
    "__deprecated",
];

/// Those a type of a method may start with.
const METHOD_QUALIFIERS: [&str; 9] = [
    "bycopy",
    "byref",
    "in",
    "inout",
    "nonnull",
    "null_unspecified",
    "nullable",
    "oneway",
    "out",
];

/// The words of C++ that C and Objective-C name things with.
const NAMES_IN_C: [&str; 21] = [
    "and",
    "catch",
    "class",
    "constexpr",
    "delete",
    "explicit",
    "export",
    "final",
    "friend",
    "mutable",
    "namespace",
    "new",
    "not",
    "operator",
    "or",
    "private",
    "protected",
    "public",
    "template",
    "this",
    "virtual",
];

/// The macros defining an enumeration from its type and its name.
const ENUMERATIONS: [&str; 8] = [
    "CF_CLOSED_ENUM",
    "CF_ENUM",
    "CF_OPTIONS",
    "NS_CLOSED_ENUM",
    "NS_ENUM",
    "NS_ERROR_ENUM",
    "NS_OPTIONS",
    "NS_TYPED_ENUM",
];

/// What the macros saying who may use a declaration, and how, start with.
const ANNOTATIONS: [&str; 16] = [
    "API_",
    "CF_SWIFT_",
    "NS_ASSUME_",
    "NS_AVAILABLE",
    "NS_CLASS_AVAILABLE",
    "NS_CLASS_DEPRECATED",
    "NS_DEPRECATED",
    "NS_DESIGNATED_",
    "NS_FORMAT_",
    "NS_REFINED_",
    "NS_RELEASES_",
    "NS_REQUIRES_",
    "NS_RETURNS_",
    "NS_SWIFT_",
    "NS_UNAVAILABLE",
    "UI_APPEARANCE_",
];

const TYPEOF: [&str; 3] = ["__typeof", "__typeof__", "typeof"];

/// The words a declaration starts with that may be left out.
const STORAGE: [&str; 4] = ["const", "extern", "inline", "static"];

/// `source` written as C++, a text of the same length. `is_c` tells that it
/// holds no C++ of its own.
pub(in super::super) fn as_cpp(source: &str, is_c: bool) -> String {
    let tokens = Tokens::of(source);
    let count = tokens.code.tokens.len();
    let mut writer = Writer {
        text: source.as_bytes().to_vec(),
        is_read: vec![false; count],
        tokens,
        is_c,
        container: None,
        braces: Vec::new(),
    };
    writer.write();
    let mut text = writer.text;
    for at in writer.braces {
        text[at] = b'{';
    }
    // Whole tokens were replaced by ASCII characters.
    String::from_utf8(text).unwrap_or_else(|_| source.to_string())
}

/// An `@interface`, an `@implementation` or a `@protocol` being read.
#[derive(Debug, Clone, Copy)]
struct Container {
    /// The token its members start at.
    start: usize,
    /// How many blocks are open in it.
    depth: usize,
}

struct Writer<'s> {
    tokens: Tokens<'s>,
    text: Vec<u8>,
    /// Whether each token has been written already.
    is_read: Vec<bool>,
    is_c: bool,
    container: Option<Container>,
    /// The bytes the bodies of the containers start at.
    braces: Vec<usize>,
}

impl Writer<'_> {
    fn write(&mut self) {
        let mut branches = Branches::default();
        for at in 0..self.is_read.len() {
            let token = self.code().token(at);
            let mut depth = self.container.map_or(0, |container| container.depth);
            branches.read_before(at, self.code(), &mut depth);
            match token {
                Some(Token::Symbol(b'{')) => depth += 1,
                Some(Token::Symbol(b'}')) => depth = depth.saturating_sub(1),
                _ => {}
            }
            if let Some(container) = &mut self.container {
                container.depth = depth;
            }
            if self.is_read[at] {
                continue;
            }
            match token {
                Some(Token::Symbol(b'@')) => self.at_sign(at),
                Some(Token::Symbol(b'[')) => {
                    if let Some(message) = self.tokens.message(at) {
                        self.message(at, &message);
                    }
                }
                Some(Token::Symbol(b'^')) => self.caret(at),
                Some(Token::Symbol(b'-' | b'+')) if self.starts_method(at) => self.method(at),
                Some(Token::Word) => self.word(at),
                _ => {}
            }
        }
    }

    fn code(&self) -> &Code<'_> {
        &self.tokens.code
    }

    fn start(&self, at: usize) -> usize {
        self.code().bytes(at).start
    }

    fn end(&self, at: usize) -> usize {
        self.code().bytes(at).end
    }

    /// Replaces `bytes` by spaces, line breaks aside.
    fn blank_bytes(&mut self, bytes: Range<usize>) {
        for byte in &mut self.text[bytes] {
            if !matches!(byte, b'\n' | b'\r') {
                *byte = b' ';
            }
        }
    }

    /// Leaves out the tokens `tokens` and what is between them.
    fn blank(&mut self, tokens: Range<usize>) {
        if tokens.is_empty() {
            return;
        }
        self.is_read[tokens.clone()].fill(true);
        self.blank_bytes(self.start(tokens.start)..self.end(tokens.end - 1));
    }

    /// Writes `written` from the start of token `at`, over it.
    fn put(&mut self, at: usize, written: &str) {
        self.blank(at..at + 1);
        self.put_at(self.start(at), written);
    }

    fn put_at(&mut self, byte: usize, written: &str) {
        self.text[byte..byte + written.len()].copy_from_slice(written.as_bytes());
    }

    /// The token after the next `;`, that of a statement starting at `at`.
    fn after_statement(&self, at: usize) -> usize {
        let mut end = at;
        while end < self.is_read.len() && !self.tokens.is(end, b';') {
            end = self.tokens.closing(end).unwrap_or(end) + 1;
        }
        (end + 1).min(self.is_read.len())
    }

    /// `@interface`, `@"text"`, `@[a, b]`, `@selector(go:)`.
    fn at_sign(&mut self, at: usize) {
        let word = self.code().text(at + 1);
        if !self.tokens.is_word(at + 1) {
            return self.literal(at);
        }
        let group = self.tokens.closing(at + 2);
        match word {
            "interface" | "implementation" | "protocol" if self.tokens.is_word(at + 2) => {
                self.container(at);
            }
            "end" => self.end_container(at),
            "property" => {
                let attributes = group.filter(|_| self.tokens.is(at + 2, b'('));
                self.blank(at..attributes.map_or(at + 2, |end| end + 1));
                self.put_at(self.start(at) + 1, "mutable");
            }
            "class" | "import" | "synthesize" | "dynamic" | "compatibility_alias" => {
                self.blank(at..self.after_statement(at));
            }
            "try" => {
                let end = self.tokens.closing(at + 2);
                let is_caught = end.is_some_and(|end| self.code().text(end + 2) == "catch");
                if is_caught {
                    self.put(at, " ");
                    self.is_read[at + 1] = true;
                } else {
                    self.blank(at..at + 2);
                }
            }
            "catch" | "throw" => {
                self.put(at, " ");
                self.is_read[at + 1] = true;
            }
            "synchronized" => {
                self.blank(at..at + 2);
                self.put_at(self.start(at), "if");
            }
            "selector" => {
                if let Some(end) = group {
                    // The first name of the selector stands for it.
                    let name = Some(at + 3).filter(|name| self.tokens.is_word(*name));
                    self.blank(at..name.unwrap_or(end + 1));
                    if let Some(name) = name {
                        self.is_read[name] = true;
                        self.blank(name + 1..end + 1);
                    } else {
                        self.put_at(self.start(at), "0");
                    }
                }
            }
            "protocol" | "encode" | "available" => {
                if let Some(end) = group {
                    self.blank(at..end + 1);
                    self.put_at(self.start(at), "0");
                }
            }
            "public" | "private" | "protected" | "package" | "optional" | "required"
            | "finally" | "autoreleasepool" => self.blank(at..at + 2),
            // `@YES`
            _ => self.blank(at..at + 1),
        }
    }

    /// `@"text"`, `@(value)`, `@[a, b]`, `@{ key: value }`, at the `@`.
    fn literal(&mut self, at: usize) {
        self.blank(at..at + 1);
        let open = at + 1;
        let is_list = self.tokens.is(open, b'[') || self.tokens.is(open, b'{');
        let Some(end) = self.tokens.closing(open).filter(|_| is_list) else {
            return;
        };
        if end == open + 1 {
            self.blank(open..end + 1);
            self.put_at(self.start(at), "0");
            return;
        }
        self.put(open, "(");
        self.put(end, ")");
        if self.tokens.is(end - 1, b',') {
            self.blank(end - 1..end);
        }
        let mut conditions = 0_usize;
        let mut next = open + 1;
        while next < end {
            if let Some(close) = self.tokens.closing(next) {
                next = close;
            } else if self.tokens.is(next, b'?') {
                conditions += 1;
            } else if self.tokens.is(next, b':') {
                if conditions == 0 {
                    self.put(next, ",");
                }
                conditions = conditions.saturating_sub(1);
            }
            next += 1;
        }
    }

    /// The header of the type token `at` starts.
    fn container(&mut self, at: usize) {
        let (kind, name) = (at + 1, at + 2);
        let is_protocol = self.code().text(kind) == "protocol";
        let next = name + 1;
        if is_protocol && (self.tokens.is(next, b';') || self.tokens.is(next, b',')) {
            return self.blank(at..self.after_statement(at));
        }
        let is_implementation = self.code().text(kind) == "implementation";
        let end = self.after_header(name + 1);
        let has_fields = self.tokens.is(end, b'{');
        self.blank(at..name);
        self.put_at(self.start(at), "class");
        self.is_read[name] = true;
        if is_implementation {
            // It is known by what the source says after the `@`.
            self.blank(name..end);
            if !has_fields {
                self.braces.push(self.start(name));
            }
        } else {
            self.supertypes(name + 1, end, has_fields);
        }
        if let Some(close) = self.tokens.closing(end).filter(|_| has_fields) {
            self.is_read[end] = true;
            self.blank(close..close + 1);
        }
        self.container = Some(Container {
            start: end,
            depth: 0,
        });
    }

    /// The token after the header of a type whose name is before token `at`:
    /// `<T> (Category) : Base<T> <P>`.
    fn after_header(&self, at: usize) -> usize {
        let mut end = at;
        loop {
            let after = match self.code().token(end) {
                Some(Token::Symbol(b'<')) => self.tokens.after_angles(end),
                Some(Token::Symbol(b'(')) => self.tokens.closing(end).map(|end| end + 1),
                Some(Token::Symbol(b':')) if self.tokens.is_word(end + 1) => Some(end + 2),
                _ => None,
            };
            match after {
                Some(after) => end = after,
                None => return end,
            }
        }
    }

    /// Writes the tokens from `at` to `end`, those after the name of a type, as
    /// what a class extends, and opens the class.
    fn supertypes(&mut self, at: usize, end: usize, has_fields: bool) {
        let mut has_supertype = false;
        let mut last = None;
        let mut next = at;
        while next < end {
            if self.tokens.is(next, b':') {
                has_supertype = true;
                self.is_read[next..next + 2].fill(true);
                next += 2;
                continue;
            }
            let after = self
                .tokens
                .after_angles(next)
                .or_else(|| self.tokens.closing(next).map(|end| end + 1))
                .unwrap_or(next + 1);
            // The arguments of a generic class come before what follows.
            let is_generic = self.tokens.is(next, b'<')
                && (self.tokens.is(after, b':')
                    || self.tokens.is(after, b'(')
                    || self.tokens.is(after, b'<')
                    || (next..after).any(|at| self.tokens.is(at, b'*')));
            if self.tokens.is(next, b'<') && !is_generic {
                self.is_read[next..after].fill(true);
                self.put(next, if has_supertype { "," } else { ":" });
                self.put(after - 1, " ");
                last = Some(self.start(after - 1));
            } else {
                self.blank(next..after);
                let is_category = self.tokens.is(next, b'(');
                last = is_category.then_some(self.start(after - 1));
            }
            next = after;
        }
        if has_fields {
            return;
        }
        let brace = last.unwrap_or_else(|| self.place_for_brace(end));
        self.braces.push(brace);
    }

    /// Where the `{` of a type whose header ends before token `end` is written:
    /// over the first character that may be left out.
    fn place_for_brace(&mut self, end: usize) -> usize {
        let from = self.end(end - 1);
        let before = self
            .code()
            .directives
            .partition_point(|(_, _, at)| *at < end);
        let directive = self.code().directives.get(before);
        let directive = directive
            .filter(|(_, _, at)| *at == end)
            .map(|(_, bytes, _)| bytes.start);
        let token = self.code().tokens.get(end).map(|(_, bytes)| bytes.start);
        let code = directive.or(token).unwrap_or(self.text.len());
        let mut at = from;
        while at < code {
            match &self.text[at..] {
                [b' ' | b'\t', ..] => return at,
                // What is left of these still starts a comment.
                [b'/', b'/', b'/', ..] => return at,
                [b'/', b'*', b'*', next, ..] if *next != b'/' => {
                    self.put_at(at + 1, "/*");
                    return at;
                }
                [b'/', b'/', ..] => {
                    let rest = self.text[at..].iter().position(|byte| *byte == b'\n');
                    at += rest.unwrap_or(1);
                }
                [b'/', b'*', ..] => {
                    let rest = self.text[at..].windows(2).position(|end| end == b"*/");
                    at += rest.unwrap_or(0) + 2;
                }
                _ => at += 1,
            }
        }
        if directive.is_some() {
            self.leave_out_directive(before);
        } else if STORAGE.contains(&self.code().text(end)) {
            self.blank(end..end + 1);
        }
        code.min(self.text.len() - 1)
    }

    /// Leaves out the directive `index`, with those closing it.
    fn leave_out_directive(&mut self, index: usize) {
        let mut depth = 0_usize;
        let mut left_out = Vec::new();
        for (directive, bytes, _) in &self.code().directives[index..] {
            if *directive == Directive::If {
                depth += 1;
            }
            if depth <= 1 && (*directive != Directive::Other || left_out.is_empty()) {
                left_out.push(bytes.clone());
            }
            if *directive == Directive::EndIf {
                depth = depth.saturating_sub(1);
            }
            if depth == 0 {
                break;
            }
        }
        for bytes in left_out {
            self.blank_bytes(bytes);
        }
    }

    fn end_container(&mut self, at: usize) {
        self.blank(at..at + 2);
        if self.container.take().is_none() {
            return;
        }
        let start = self.start(at);
        // `{};` for a type without members.
        let is_empty = self.braces.last() == Some(&start);
        self.put_at(start + usize::from(is_empty), "};");
    }

    /// Whether the `-` or the `+` at token `at` starts a method.
    fn starts_method(&self, at: usize) -> bool {
        let Some(container) = self.container.filter(|container| container.depth == 0) else {
            return false;
        };
        let is_named = self.tokens.is_word(at + 1) || self.tokens.is(at + 1, b'(');
        if !is_named || at <= container.start {
            return is_named;
        }
        let before = at - 1;
        self.tokens.is(before, b';')
            || self.tokens.is(before, b'}')
            // The first one of a branch, after the `{` of another.
            || self.code().has_directive_before(at)
            // A macro, or `@optional`.
            || self.code().starts_line(at)
                && (self.tokens.is_word(before) || self.tokens.is(before, b')'))
    }

    /// `- (void)go:(int)speed;`, or its definition.
    fn method(&mut self, at: usize) {
        let Some(method) = self.tokens.method(at + 1) else {
            return;
        };
        let mut end = method.end;
        while end < self.is_read.len() && !self.tokens.is(end, b';') && !self.tokens.is(end, b'{') {
            end = self.tokens.closing(end).unwrap_or(end) + 1;
        }
        if end >= self.is_read.len() {
            return;
        }
        // `- (void)start; {`
        if self.tokens.is(end, b';') && self.tokens.is(end + 1, b'{') {
            end += 1;
        }
        self.blank(at..at + 1);
        if let Some((open, close)) = method.returned {
            self.type_of_method(open, close);
        }
        // Its attributes: `NS_DESIGNATED_INITIALIZER`.
        self.blank(method.end..end);
        let is_defined = self.tokens.is(end, b'{');
        if !(is_defined && !method.parameters.is_empty() && self.parameters(&method, end)) {
            self.without_parameters(&method, at, end);
        }
    }

    /// Writes the type in the brackets `open` and `close`, of a method or of
    /// one of its parameters.
    fn type_of_method(&mut self, open: usize, close: usize) {
        self.put(open, " ");
        self.put(close, " ");
        let mut first = open + 1;
        while METHOD_QUALIFIERS.contains(&self.code().text(first)) {
            self.blank(first..first + 1);
            first += 1;
        }
        // `(void (^)(int))`, `(void (*)(int))`
        let is_block = (open + 1..close).any(|at| {
            self.tokens.is(at, b'^') || self.tokens.is(at, b'(') && self.tokens.is(at + 1, b'*')
        });
        let is_any = first + 1 == close && self.code().text(first) == "id";
        if is_block || is_any {
            self.blank(open..close + 1);
            self.put_at(self.start(open), "auto");
        }
    }

    /// Writes the parameters of the method whose body starts at token `body` as
    /// those of a function. Whether there is room for it.
    fn parameters(&mut self, method: &Method, body: usize) -> bool {
        let last = method.end - 1;
        let between = self.end(last)..self.start(body);
        let room = between.clone().find(|at| self.text[*at] == b' ');
        let (closing, brace) = match room {
            Some(room) => (room, None),
            None => match self.room_in_body(body) {
                Some(brace) => (self.start(body), Some(brace)),
                None => return false,
            },
        };
        for (index, (part, (written, name))) in
            method.parts.iter().zip(&method.parameters).enumerate()
        {
            let Some(colon) = part.colon else {
                return false;
            };
            if let Some((open, close)) = written {
                self.type_of_method(*open, *close);
                self.blank(close + 1..*name);
            }
            match (index, part.name) {
                (0, Some(name)) => {
                    self.is_read[name] = true;
                    self.put(colon, "(");
                }
                (0, None) => return false,
                (_, name) => {
                    self.blank(name.unwrap_or(colon)..colon + 1);
                    self.put_at(self.start(colon), ",");
                }
            }
        }
        self.text[closing] = b')';
        if let Some(brace) = brace {
            self.text[brace] = b'{';
        }
        true
    }

    /// Where the `{` at token `body` may be moved to: the first space after it,
    /// with nothing but line breaks between.
    fn room_in_body(&self, body: usize) -> Option<usize> {
        let from = self.end(body);
        let blank = |byte: &u8| matches!(byte, b'\n' | b'\r');
        let at = from
            + self.text[from..]
                .iter()
                .take_while(|byte| blank(byte))
                .count();
        matches!(self.text.get(at), Some(b' ' | b'\t')).then_some(at)
    }

    /// Writes the method, whose sign is token `sign` and whose body or whose `;`
    /// is token `end`, as a function without parameters: `s()` for `start`, its
    /// first letter being enough for the name to be read from the source.
    fn without_parameters(&mut self, method: &Method, sign: usize, end: usize) {
        let first = method.parts.first().copied();
        let Some(Part { name, colon }) = first else {
            return;
        };
        let Some(start) = name.or(colon) else {
            return;
        };
        self.blank(start..method.end);
        let end = self.start(end);
        let room = |from: usize, text: &[u8]| -> Vec<usize> {
            let bytes = (from..end).filter(|at| !matches!(text[*at], b'\n' | b'\r'));
            let blank = bytes.take_while(|at| matches!(text[*at], b' ' | b'\t'));
            blank.take(3).collect()
        };
        let mut written = room(self.start(start), &self.text);
        if written.len() < 3
            && let Some((_, close)) = method.returned
        {
            // `(M *)go;`: over the `)`, where the name is no part of the type.
            let mut from = self.start(close)..end;
            let from = from.find(|at| !is_word_byte(self.text[at - 1]));
            written = room(from.unwrap_or(end), &self.text);
        }
        if written.len() < 3 {
            // `(void)go;`, whose type is left out, or `- x;`. The `{` of the
            // class may be written over the sign.
            self.blank(sign..start);
            let sign = self.start(sign);
            let is_brace = self.braces.last() == Some(&sign);
            written = room(sign + usize::from(is_brace), &self.text);
        }
        if let [name, open, close] = written[..] {
            let first = self.code().source.as_bytes()[name];
            let is_letter = first.is_ascii_alphabetic() || first == b'_';
            self.text[name] = if is_letter { first } else { b'x' };
            self.text[open] = b'(';
            self.text[close] = b')';
        }
    }

    /// `[motor go:1 to:2]`, whose `[` is token `at`.
    fn message(&mut self, at: usize, message: &Message) {
        let Some(first) = message.parts.first() else {
            return;
        };
        let Some(selector) = first.name.or(first.colon) else {
            return;
        };
        let room = self.start(selector) - 1;
        // After a cast, the receiver is what the cast of the message holds.
        let is_cast = at > 0 && self.tokens.is(at - 1, b')');
        let is_grouped = message.is_prefixed && !is_cast && matches!(self.text[room], b' ' | b'\t');
        let bracket = match is_grouped {
            true => "(",
            false if self.is_first_of_object(at) => "!",
            false => " ",
        };
        self.put(at, bracket);
        if is_grouped {
            self.text[room] = b')';
        }
        for (index, part) in message.parts.iter().enumerate() {
            let (Some(start), Some(end)) = (part.name.or(part.colon), part.colon.or(part.name))
            else {
                continue;
            };
            self.blank(start..end + 1);
            // The `:` leaves room for the `[]` of a block.
            self.put_at(self.start(start), if index == 0 { "(" } else { "," });
        }
        self.put(message.end, ")");
    }

    /// Whether the message at `at` is what an object is made with, `Box<int>
    /// box([[A alloc] init])`: `box(A () ())` would declare a function.
    fn is_first_of_object(&self, at: usize) -> bool {
        let Some(of_type) = at.checked_sub(3) else {
            return false;
        };
        let is_type = matches!(self.code().token(of_type), Some(Token::Word))
            && !matches!(self.code().text(of_type), "return" | "else");
        self.tokens.is(at - 1, b'(')
            && self.tokens.is_word(at - 2)
            && (is_type || self.tokens.is(of_type, b'>'))
    }

    /// `^{ … }`, `^(int a) { … }`, or `(^name)(int a)`.
    fn caret(&mut self, at: usize) {
        let mut name = at + 1;
        while QUALIFIERS.contains(&self.code().text(name)) {
            name += 1;
        }
        let is_named = self.tokens.is_word(name)
            && (self.tokens.is(name + 1, b')') || self.tokens.is(name + 1, b'['));
        if self.tokens.is(name, b')') || is_named {
            return self.put(at, "*");
        }
        // Nothing but a block has a body.
        let Some((parameters, body)) = self.tokens.block(at) else {
            return;
        };
        let caret = self.start(at);
        self.blank(at..parameters.unwrap_or(body));
        if caret > 0 && self.text[caret - 1] == b' ' {
            self.put_at(caret - 1, "[]");
        } else if self.start(at + 1) > caret + 1 || at + 1 < parameters.unwrap_or(body) {
            self.put_at(caret, "[]");
        } else if let Some(brace) = self.room_in_body(body) {
            // `run(^{`, `run(^(int a) {`
            self.blank(at..body + 1);
            self.put_at(caret, "[]");
            self.text[brace] = b'{';
        }
    }

    fn word(&mut self, at: usize) {
        let word = self.code().text(at);
        let is_called = self.tokens.is(at + 1, b'(');
        let group = self.tokens.closing(at + 1).filter(|_| is_called);
        let is_member = at.checked_sub(1).is_some_and(|before| {
            self.tokens.is(before, b'.')
                || self.tokens.is(before, b'>') && before > 0 && self.tokens.is(before - 1, b'-')
        });
        let is_in_method = self.container.is_some_and(|container| container.depth > 0);
        let is_given = self.tokens.is(at + 1, b'=') && !self.tokens.is(at + 2, b'=');
        if word == "self" && is_in_method && !is_member && !is_given {
            self.put(at, "this");
        } else if QUALIFIERS.contains(&word) {
            self.blank(at..at + 1);
        } else if ANNOTATIONS.iter().any(|start| word.starts_with(start)) {
            self.blank(at..group.unwrap_or(at) + 1);
        } else if word == "for"
            && let Some(end) = group
        {
            let mut inner = at + 2..end;
            if let Some(within) = inner.find(|at| self.code().text(*at) == "in") {
                self.put(within, ":");
            }
        } else if TYPEOF.contains(&word)
            && let Some(end) = group
        {
            self.blank(at..end + 1);
            self.put_at(self.start(at), "auto");
        } else if ENUMERATIONS.contains(&word)
            && let Some(end) = group
        {
            self.enumeration(at, end);
        } else if matches!(word, "id" | "Class") && self.tokens.is(at + 1, b'<') {
            self.qualified_id(at);
        } else if self.is_c && NAMES_IN_C.contains(&word) {
            let first = word.as_bytes()[0].to_ascii_uppercase();
            self.is_read[at] = true;
            let start = self.start(at);
            self.text[start] = first;
        }
    }

    /// `typedef NS_ENUM(NSInteger, Mode) {`, a macro whose `)` is token `end`.
    fn enumeration(&mut self, at: usize, end: usize) {
        let comma = (at + 2..end).find(|at| self.tokens.is(*at, b','));
        let name = comma.map_or(end, |comma| comma + 1);
        self.blank(at..name);
        self.put_at(self.start(at), "enum");
        self.blank(end..end + 1);
        if at > 0 && self.code().text(at - 1) == "typedef" {
            self.blank(at - 1..at);
        }
    }

    /// `id<Startable> motor` is a pointer to what its first protocol tells.
    fn qualified_id(&mut self, at: usize) {
        let Some(after) = self.tokens.after_angles(at + 1) else {
            return;
        };
        let protocol = at + 2;
        self.blank(at..protocol);
        self.blank(protocol + 1..after);
        self.put_at(self.start(after - 1), "*");
    }
}

/// Whether the file of Objective-C, or of MATLAB, `source` is one of the
/// first.
pub(crate) fn is_objective_c(source: &str) -> bool {
    let code = Code::of(source);
    let includes = |(_, bytes, _): &(Directive, Range<usize>, usize)| {
        let line = &source[bytes.clone()];
        let rest = line.trim_start_matches('#').trim_start();
        let word = word_of(line);
        let named = rest[word.len()..].trim_start();
        matches!(word, "import" | "include" | "import_next") && named.starts_with(['"', '<'])
    };
    code.directives.iter().any(includes) || declares_types(&code)
}

/// Whether the header `source` holds Objective-C, by what C and C++ have no use
/// for: an `@interface`, a `@class`, the type of a block.
pub(crate) fn is_objc_header(source: &str) -> bool {
    let code = Code::of(source);
    let is_block = |at: usize| code.is_symbol(at, b'(') && code.is_symbol(at + 1, b'^');
    declares_types(&code) || (0..code.tokens.len()).any(is_block)
}

fn declares_types(code: &Code<'_>) -> bool {
    let starts = |at: usize| {
        code.is_symbol(at, b'@')
            && (at == 0 || code.starts_line(at) || code.is_symbol(at - 1, b';'))
            && matches!(
                code.text(at + 1),
                "interface" | "implementation" | "protocol" | "class" | "import"
            )
            && code.token(at + 2) == Some(Token::Word)
    };
    (0..code.tokens.len()).any(starts)
}

/// Whether the Objective-C of the header `source` is beside C++.
pub(crate) fn has_cpp(source: &str) -> bool {
    let code = Code::of(source);
    (0..code.tokens.len()).any(|at| match code.text(at) {
        "::" => code.token(at + 1) == Some(Token::Word),
        "template" => code.is_symbol(at + 1, b'<'),
        "namespace" => code.token(at + 1) == Some(Token::Word) && code.is_symbol(at + 2, b'{'),
        _ => false,
    })
}

#[cfg(test)]
mod tests;
