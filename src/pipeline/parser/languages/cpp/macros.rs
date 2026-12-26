//! The macros a C or C++ grammar cannot read.
//!
//! The grammars know none: `API` in `API int open();` is a word too many. So
//! are those of `struct API Repo {`, `void IRAM_ATTR run()`,
//! `int open() NOEXCEPT;` and `log("%" PRIu32 SUFFIX)`. Each makes a small
//! error, and many in one file an error of all of it. A macro is told by the
//! words around it: a declaration has one type and one name.

use std::ops::Range;

use super::arguments;
use super::state::{Around, State};
use super::tokens::{Code, TYPE_WORDS, Token};

/// The keywords a type is declared with.
pub(super) const TYPE_KEYWORDS: [&str; 4] = ["class", "struct", "union", "enum"];

/// The words of a declaration that are neither its type nor its name.
pub(super) const SPECIFIERS: [&str; 33] = [
    "_Atomic",
    "_Nonnull",
    "_Noreturn",
    "__extension__",
    "__forceinline",
    "__inline",
    "__inline__",
    "__restrict__",
    "__thread",
    "const",
    "consteval",
    "constexpr",
    "constinit",
    "explicit",
    "export",
    "extern",
    "friend",
    "inline",
    "mutable",
    "noreturn",
    "register",
    "restrict",
    "static",
    "thread_local",
    "typedef",
    "typename",
    "virtual",
    "volatile",
    "__cdecl",
    "__fastcall",
    "__stdcall",
    "__thiscall",
    "__vectorcall",
];

/// Those followed by a group.
const ATTRIBUTES: [&str; 4] = ["__attribute", "__attribute__", "__declspec", "alignas"];

/// Those followed by one that are the type of a declaration.
const TYPE_OPERATORS: [&str; 3] = ["__typeof__", "decltype", "typeof"];

/// What the grammars read after the parameters of a function.
const QUALIFIERS: [&str; 12] = [
    "__asm",
    "__asm__",
    "__attribute",
    "__attribute__",
    "asm",
    "const",
    "final",
    "noexcept",
    "override",
    "throw",
    "try",
    "volatile",
];

/// The words of the languages a declaration has none of.
pub(super) const KEYWORDS: [&str; 52] = [
    "__asm",
    "__asm__",
    "_Static_assert",
    "alignof",
    "and",
    "and_eq",
    "asm",
    "bitand",
    "bitor",
    "break",
    "case",
    "catch",
    "co_await",
    "co_return",
    "co_yield",
    "concept",
    "const_cast",
    "continue",
    "default",
    "delete",
    "do",
    "dynamic_cast",
    "else",
    "false",
    "for",
    "goto",
    "if",
    "namespace",
    "new",
    "not",
    "not_eq",
    "nullptr",
    "operator",
    "or",
    "or_eq",
    "private",
    "protected",
    "public",
    "reinterpret_cast",
    "requires",
    "return",
    "sizeof",
    "static_assert",
    "static_cast",
    "switch",
    "template",
    "this",
    "throw",
    "try",
    "typeid",
    "using",
    "while",
];

/// The operators written as words.
pub(super) const OPERATORS: [&str; 9] = [
    "and", "and_eq", "bitand", "bitor", "not_eq", "or", "or_eq", "xor", "xor_eq",
];

/// The keywords a declaration or a statement starts with.
const STARTS: [&str; 21] = [
    "break",
    "case",
    "continue",
    "default",
    "delete",
    "do",
    "for",
    "goto",
    "if",
    "namespace",
    "private",
    "protected",
    "public",
    "return",
    "static_assert",
    "switch",
    "template",
    "throw",
    "try",
    "using",
    "while",
];

/// The words of C++ that open a section of a class: `public:`.
pub(super) const ACCESS_WORDS: [&str; 3] = ["public", "private", "protected"];

/// The macros of Qt before a call, which stand for nothing.
const EMIT: [&str; 2] = ["emit", "Q_EMIT"];

/// How many tokens the words of a declaration take before its brackets, at
/// most.
const MAX_WORDS: usize = 512;

/// What to change for the grammar to read a macro.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Change {
    /// These tokens are left out, the first being the name of the macro.
    LeaveOut {
        tokens: Range<usize>,
        /// The first token of the declaration the macro is on.
        target: usize,
        /// Whether the statement before them ends there.
        ends: bool,
    },
    /// The statement before this token ends.
    End(usize),
    /// These tokens are the body of the function read: `{ … }` is what the
    /// macro stands for.
    Body(Range<usize>),
    /// These tokens are what is between the name of a function without a type
    /// and its body: its parameters, and those of them `declared` after.
    Untyped {
        tokens: Range<usize>,
        declared: Range<usize>,
    },
    /// The text of these tokens is this byte.
    Write { tokens: Range<usize>, byte: u8 },
}

/// `LIMIT`, `MAX_SIZE_2`: a name written as those of macros are.
pub(super) fn is_macro_name(name: &str) -> bool {
    let is_part = |c: char| c.is_uppercase() || c == '_' || c.is_numeric();
    name.chars().all(is_part) && name.chars().any(char::is_alphabetic)
}

/// Whether `word` is a macro CMSIS, Linux and others give the word `asm`.
fn is_assembly(word: &str) -> bool {
    matches!(
        word,
        "__ASM" | "__ASM__" | "ASM" | "asm_inline" | "asm_volatile_goto"
    )
}

/// Whether the token `at` is a word that may be a name.
pub(super) fn is_name(code: &Code<'_>, at: usize) -> bool {
    let text = code.text(at);
    code.token(at) == Some(Token::Word)
        && !KEYWORDS.contains(&text)
        && !SPECIFIERS.contains(&text)
        && !ATTRIBUTES.contains(&text)
        && !TYPE_WORDS.contains(&text)
        && !TYPE_KEYWORDS.contains(&text)
        && !TYPE_OPERATORS.contains(&text)
        && !OPERATORS.contains(&text)
}

/// Leaves `tokens` out of an expression.
pub(super) fn leave_out(tokens: Range<usize>) -> Change {
    leave_out_of(tokens.start, tokens)
}

/// Leaves `tokens` out of the declaration starting at token `target`.
fn leave_out_of(target: usize, tokens: Range<usize>) -> Change {
    Change::LeaveOut {
        tokens,
        target,
        ends: false,
    }
}

/// What to change for the grammar to read the macros found at token `at`, some
/// of which may be after it.
pub(super) fn changes_at(code: &Code<'_>, at: usize, state: &State) -> Vec<Change> {
    let finder = Finder { code, state, at };
    match code.token(at) {
        Some(Token::Word) => finder.at_word(),
        Some(Token::Symbol(b'(')) => {
            let arguments = arguments::unreadable(code, at, state);
            arguments.into_iter().map(leave_out).collect()
        }
        Some(Token::Symbol(symbol)) => finder.at_symbol(symbol).into_iter().collect(),
        Some(Token::Literal) => finder.data().into_iter().collect(),
        _ => Vec::new(),
    }
}

/// A word of a declaration that is its type, its name or a macro.
#[derive(Clone, Debug)]
struct Name {
    tokens: Range<usize>,
    has_arguments: bool,
    is_macro: bool,
}

/// The words a declaration starts with.
#[derive(Debug, Default)]
struct Words {
    names: Vec<Name>,
    /// How many of them come before a word that is its type, `int` or
    /// `struct point`: these are macros.
    before_type: Option<usize>,
    /// Whether it is that of a constructor: `explicit`.
    is_explicit: bool,
    is_typedef: bool,
    /// The token after them.
    end: usize,
}

/// What a declaration goes on with after its first words.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Nothing of it: the words before are of another one.
    Start,
    /// `*`, `&` or an operator: they are its type.
    Declarator,
    /// `(`, `;` or `=`: they are its type and its name.
    Name,
    /// It is none.
    Expression,
}

struct Finder<'a> {
    code: &'a Code<'a>,
    state: &'a State,
    at: usize,
}

impl Finder<'_> {
    fn at_word(&self) -> Vec<Change> {
        let (code, state, at) = (self.code, self.state, self.at);
        let last = state.last.map_or("", |last| code.text(last));
        if let Some(found) = self.among_strings() {
            return vec![found];
        }
        if code.text(at) == "template" {
            return self.in_template_parameters();
        }
        if code.text(at) == "namespace" {
            return self.around_name_of_namespace();
        }
        if TYPE_KEYWORDS.contains(&code.text(at)) && !matches!(last, "(" | "<" | ",") {
            let found = self.before_name_of_type();
            if !found.is_empty() {
                return found;
            }
        }
        if state.starts_statement() {
            return self.starting_statement();
        }
        if self.follows_reference_qualifier() {
            return self.trailing();
        }
        if state.follows_type() || matches!(last, "*" | "&") {
            return self.in_declarator();
        }
        match (state.around(), last) {
            (_, "this") if is_name(code, at) => vec![leave_out(at..code.after_arguments(at + 1))],
            (Around::Parameters, "(" | ",") => self.in_parameter(),
            (Around::Arguments, "(" | ",") => self.in_argument(),
            (_, "<") => self.in_argument(),
            (Around::Declarations | Around::Statements, _) if self.follows_declared() => {
                vec![leave_out(at..code.after_arguments(at + 1))]
            }
            _ if state.follows_whole_value(code) => self.after_value(),
            (Around::Statements, ")" | "do") => self.after_condition(),
            (Around::Values, "{" | ",") => self.among_values().into_iter().collect(),
            (Around::Declarations, _) if state.closed == Some(Around::Parameters) => {
                self.trailing()
            }
            (Around::Declarations | Around::Statements | Around::Parameters, _)
                if state.closed == Some(Around::Index) =>
            {
                self.trailing()
            }
            _ => Vec::new(),
        }
    }

    /// Whether the macro here is after one of the names of a declaration but
    /// the first one, or after the size of a field: `int a, b UNUSED;`,
    /// `int mode : 4 PACKED;`.
    fn follows_declared(&self) -> bool {
        let (code, at) = (self.code, self.at);
        let Some(last) = self.state.last.filter(|last| *last > 0) else {
            return false;
        };
        let is_named = match code.token(last) {
            Some(Token::Word) => is_name(code, last) && code.is_symbol(last - 1, b','),
            Some(Token::Literal) => self.state.is_in_class() && code.is_symbol(last - 1, b':'),
            _ => false,
        };
        let after = code.after_arguments(at + 1);
        is_named
            && is_macro_name(code.text(at))
            && matches!(code.token(after), Some(Token::Symbol(b';' | b',' | b'=')))
    }

    /// Whether what is before is the `&` or the `&&` after the parameters of
    /// a function: `Repo &set(int size) & NOEXCEPT {`.
    fn follows_reference_qualifier(&self) -> bool {
        let (code, state) = (self.code, self.state);
        let is_sign = |at: &usize| code.is_symbol(*at, b'&');
        let Some(last) = state.last.filter(is_sign) else {
            return false;
        };
        let is_qualifier = |at: &usize| matches!(code.text(*at), "const" | "volatile");
        let before = (0..last).rev().find(|at| !is_sign(at) && !is_qualifier(at));
        state.around() == Around::Declarations
            && state.has_parameters()
            && before.is_some_and(|before| code.is_symbol(before, b')'))
    }

    /// The macros among strings: `PRIu32` in `"%" PRIu32`, `STR(x)` in
    /// `STR(x) "\n"`.
    fn among_strings(&self) -> Option<Change> {
        let (code, at) = (self.code, self.at);
        let text = code.text(at);
        if !is_name(code, at) || QUALIFIERS.contains(&text) {
            return None;
        }
        let is_string = |at: usize| code.text(at).ends_with('"');
        let after = code.after_arguments(at + 1);
        let follows_string = self.state.last.is_some_and(|last| {
            let before = last.checked_sub(1).map_or("", |before| code.text(before));
            // `"text"s`
            let is_suffix = code.bytes(last).end == code.bytes(at).start
                && !text.starts_with(|c: char| c.is_uppercase());
            is_string(last) && !is_suffix && !matches!(before, "extern" | "operator")
        });
        let precedes_string = after > at + 1 && is_string(after);
        let is_one = follows_string || precedes_string && !self.state.starts_statement();
        is_one.then(|| leave_out(at..after))
    }

    /// The values among declarations that do not start with a word.
    fn at_symbol(&self, symbol: u8) -> Option<Change> {
        let (code, at) = (self.code, self.at);
        match symbol {
            b'{' if code.is_symbol(code.after_group(at), b',') => self.data(),
            b'-' | b'+' if code.token(at + 1) == Some(Token::Literal) => self.data(),
            _ => None,
        }
    }

    /// The values among declarations of a file others include: `1, 2, 3,`.
    fn data(&self) -> Option<Change> {
        let (code, at) = (self.code, self.at);
        if !self.state.starts_statement() || self.state.around() != Around::Declarations {
            return None;
        }
        let is_value = |at: usize| match code.token(at) {
            None | Some(Token::Symbol(b'}')) => false,
            Some(Token::Word) => {
                let after = code.after_arguments(at + 1);
                matches!(code.token(after), None | Some(Token::Symbol(b',' | b'}')))
            }
            _ => true,
        };
        let mut end = at;
        while is_value(end) {
            end = code.after_group(end).max(end + 1);
        }
        Some(leave_out(at..end))
    }

    /// `, ENABLE_IF(!is_enum<T>)` in `template <typename T, ENABLE_IF(!is_enum<T>)>`
    /// and the `*` of `template <typename T = int *>` and of
    /// `template <int * = nullptr>`.
    fn in_template_parameters(&self) -> Vec<Change> {
        let code = self.code;
        let mut found = Vec::new();
        let end = match code.is_symbol(self.at + 1, b'<') {
            true => code.after_template(self.at + 1),
            false => None,
        };
        let mut at = self.at + 2;
        while at + 1 < end.unwrap_or(0) {
            let is_first = matches!(code.text(at - 1), "<" | ",");
            let after = code.after_arguments(at + 1);
            if is_first && after > at + 1 && is_name(code, at) {
                // With one of the commas around it.
                let start = if code.is_symbol(at - 1, b',') {
                    at - 1
                } else {
                    at
                };
                let is_only = start == at && code.is_symbol(after, b',');
                found.push(leave_out_of(at, start..after + usize::from(is_only)));
                at = after;
            } else if code.is_symbol(at, b'*') && matches!(code.text(at + 1), "," | ">" | "=") {
                found.push(leave_out(at..at + 1));
                at += 1;
            } else {
                let after = code.after_template(at);
                at = after.unwrap_or_else(|| code.after_group(at)).max(at + 1);
            }
        }
        found
    }

    /// The macros and the attributes around the name of a namespace:
    /// `VISIBLE(default)` in `namespace eng VISIBLE(default) {`.
    fn around_name_of_namespace(&self) -> Vec<Change> {
        let code = self.code;
        let mut names: Vec<Range<usize>> = Vec::new();
        let mut found: Vec<Range<usize>> = Vec::new();
        let mut at = self.at + 1;
        loop {
            let after = match code.token(at) {
                Some(Token::Word) => code.after_path(at + 1),
                // `[[deprecated]]`
                Some(Token::Symbol(b'[')) if code.after_group(at) > at => {
                    at = code.after_group(at);
                    continue;
                }
                Some(Token::Symbol(b'{')) => break,
                _ => return Vec::new(),
            };
            let end = code.after_arguments(after);
            let is_one = is_name(code, at) && end == after;
            if is_one { &mut names } else { &mut found }.push(at..end);
            at = end;
        }
        let name = names.iter().position(|name| !self.is_macro(name));
        if let Some(name) = name.or(names.len().checked_sub(1)) {
            names.remove(name);
        }
        found.append(&mut names);
        found
            .into_iter()
            .map(|tokens| leave_out_of(self.at, tokens))
            .collect()
    }

    /// The macros between `class` and the name of the class: `API` in
    /// `class API Repo : public Base {`, `DLL(core)` in
    /// `class DLL(core) Repo {`. None unless what follows is a definition.
    fn before_name_of_type(&self) -> Vec<Change> {
        let code = self.code;
        let mut macros: Vec<Range<usize>> = Vec::new();
        let mut name: Option<Range<usize>> = None;
        let mut at = self.at + 1;
        while at < self.at + MAX_WORDS {
            let text = code.text(at);
            match code.token(at) {
                // `[[nodiscard]]`
                Some(Token::Symbol(b'[')) if code.after_group(at) > at => at = code.after_group(at),
                // `class Repo final`, `enum class Mode`
                Some(Token::Word)
                    if matches!(text, "final" | "sealed" | "abstract") && name.is_some()
                        || matches!(text, "class" | "struct") && name.is_none() =>
                {
                    at += 1;
                }
                Some(Token::Word) if ATTRIBUTES.contains(&text) => {
                    at = code.after_arguments(at + 1)
                }
                Some(Token::Word) if code.is_symbol(at + 1, b'(') => {
                    // `struct point make(int x) {` is a function.
                    let after = code.after_group(at + 1);
                    if name.is_some() || !macros.is_empty() || after == at + 1 {
                        return Vec::new();
                    }
                    macros.push(at..after);
                    at = after;
                }
                Some(Token::Word) => {
                    // `Outer::Inner`, `Vec<T *>`
                    let word = at..code.after_path(at + 1);
                    at = word.end;
                    // `struct point PACKED {`
                    let is_named = name.as_ref().is_some_and(|name| !self.is_macro(name));
                    if is_named && self.is_macro(&word) {
                        macros.push(word);
                    } else {
                        macros.extend(name.replace(word));
                    }
                }
                Some(Token::Symbol(b'{' | b':')) => break,
                _ => return Vec::new(),
            }
        }
        // `struct point origin {1, 2};`
        let is_code = self.state.around() == Around::Statements;
        let is_type = !is_code || macros.iter().all(|tokens| self.is_macro(tokens));
        if name.is_none() || !is_type {
            return Vec::new();
        }
        let left_out = |tokens| leave_out_of(self.at, tokens);
        macros.into_iter().map(left_out).collect()
    }

    /// Whether the word at the start of `tokens`, which may have arguments, is
    /// written as a macro.
    fn is_macro(&self, tokens: &Range<usize>) -> bool {
        let is_word = tokens.len() == 1 || self.code.is_symbol(tokens.start + 1, b'(');
        is_word && is_macro_name(self.code.text(tokens.start))
    }

    /// Those of a statement or a declaration starting here.
    fn starting_statement(&self) -> Vec<Change> {
        let at = self.at;
        if self.code.text(at + 1) == "typedef" {
            return vec![leave_out_of(at + 1, at..at + 1)];
        }
        let found = if self.state.around() == Around::Statements {
            self.unended_statement()
        } else {
            self.section_of_class().or_else(|| self.unended_call())
        };
        if let Some(found) = found {
            return vec![found];
        }
        let words = self.words();
        let (needs_type, needs_name) = match self.next_after(&words) {
            Next::Start => (false, false),
            Next::Declarator => (true, false),
            Next::Name => (!self.is_constructor(&words), true),
            Next::Expression => return Vec::new(),
        };
        let left = self.excess(&words, needs_type, needs_name);
        // What the declaration starts with once it is read.
        let mut target = at;
        for tokens in &left {
            if tokens.start == target {
                target = tokens.end;
            }
        }
        left.into_iter()
            .map(|tokens| leave_out_of(target, tokens))
            .collect()
    }

    /// `slots` in `public slots:`, and `signals:`, of a class of Qt. So are a
    /// field without name, `uint8_t : 4;`, which the grammars lack, and a
    /// macro given values.
    fn section_of_class(&self) -> Option<Change> {
        let (code, at) = (self.code, self.at);
        if self.state.is_in_class() && !ACCESS_WORDS.contains(&code.text(at)) {
            let mut colon = at;
            while matches!(code.token(colon), Some(Token::Word | Token::Scope)) {
                colon += 1;
            }
            let is_type = (at..colon).all(|word| !is_name(code, word));
            let is_field = code.is_symbol(colon, b':') && code.is_symbol(colon + 2, b';');
            if is_field && (is_type || code.after_path(at + 1) == colon) {
                return Some(leave_out(at..colon + 3));
            }
        }
        let is_section =
            |at: usize| code.token(at) == Some(Token::Word) && code.is_symbol(at + 1, b':');
        if ACCESS_WORDS.contains(&code.text(at)) && is_section(at + 1) {
            return Some(leave_out(at + 1..at + 2));
        }
        let is_named = matches!(code.text(at), "signals" | "Q_SIGNALS");
        if is_named && is_section(at) {
            return Some(leave_out(at..at + 2));
        }
        // `CASTER(Repo, name("repo"));`, which reads as a function.
        let after = code.after_arguments(at + 1);
        let has_value = |at: usize| match code.token(at) {
            Some(Token::Literal) => true,
            Some(Token::Symbol(byte)) => !b",<>*&".contains(&byte),
            _ => false,
        };
        let is_macro = is_macro_name(code.text(at))
            && self.state.is_in_class()
            && !self.state.is_name_of_class(code, code.text(at));
        if !is_macro || after == at + 1 {
            return None;
        }
        if code.is_symbol(after, b'=') {
            // `FIELD(int, size) = 3;`
            let mut end = after;
            while !matches!(code.token(end), None | Some(Token::Symbol(b';' | b'}'))) {
                end = code.after_group(end).max(end + 1);
            }
            return Some(leave_out(at..end));
        }
        let is_call = code.is_symbol(after, b';') && (at + 2..after - 1).any(has_value);
        is_call.then(|| leave_out(at..after))
    }

    /// The end of a call that another statement follows, being a macro:
    /// `list_for_each(pos, head) {`, `CHECK(x)` before `run();`. That of
    /// `emit changed();` is of no use, nor are the assembly of `__ASM ("nop")`
    /// and the `FOREVER` of `FOREVER { run(); }`.
    fn unended_statement(&self) -> Option<Change> {
        let (code, at) = (self.code, self.at);
        let text = code.text(at);
        if EMIT.contains(&text) && code.token(at + 1) == Some(Token::Word) {
            return Some(leave_out(at..at + 1));
        }
        if is_assembly(text) {
            let is_volatile = matches!(code.text(at + 1), "volatile" | "__volatile__");
            let after = code.after_arguments(at + 1 + usize::from(is_volatile));
            return Some(leave_out(at..after));
        }
        if !is_name(code, at) {
            return None;
        }
        let after = code.after_arguments(at + 1);
        let next = code.token(after)?;
        // `CATCH(...) {`
        let takes_any = after == at + 6 && code.is_symbol(at + 2, b'.');
        if (after == at + 1 || takes_any) && self.holds_statements(after) {
            return Some(leave_out(at..after));
        }
        let is_alone = || is_macro_name(text) && code.starts_line(after);
        let is_unended = match next {
            Token::Symbol(b'{' | b'}') => after > at + 1,
            Token::Word if OPERATORS.contains(&code.text(after)) => false,
            Token::Word => after > at + 1 || is_alone(),
            _ => false,
        };
        if !is_unended {
            return None;
        }
        let is_block = code.is_symbol(after, b'{');
        self.end_before(after)
            .or_else(|| (!is_block).then(|| leave_out(at..after)))
    }

    /// Whether the token `open` is the `{` of a block: no list is empty, has a
    /// `;` or starts as a statement does.
    fn holds_statements(&self, open: usize) -> bool {
        let code = self.code;
        if !code.is_symbol(open, b'{') {
            return false;
        }
        // One a conditional leaves open has no end.
        let mut at = open + 1;
        if code.is_symbol(at, b'}') || STARTS.contains(&code.text(at)) {
            return true;
        }
        loop {
            match code.token(at) {
                Some(Token::Symbol(b';')) => return true,
                None | Some(Token::Symbol(b'}')) => return false,
                _ => at = code.after_group(at).max(at + 1),
            }
        }
    }

    /// Ends the statement before the token `at`, if there is room for it: not
    /// after a directive.
    fn end_before(&self, at: usize) -> Option<Change> {
        let before = self.code.bytes(at).start.checked_sub(1)?;
        let has_room = matches!(self.code.source.as_bytes()[before], b' ' | b'\t');
        (has_room && !self.code.has_directive_before(at)).then_some(Change::End(at))
    }

    /// A call among declarations that another one follows:
    /// `rb_gen(static, tree_)` before `static int open() {`, or
    /// `DEPRECATED("…")` before `void run();`.
    fn unended_call(&self) -> Option<Change> {
        let (code, at) = (self.code, self.at);
        let after = code.after_arguments(at + 1);
        if after == at + 1 || !is_name(code, at) {
            return None;
        }
        let is_macro = is_macro_name(code.text(at));
        let is_unended = match code.token(after) {
            Some(Token::Word) => self.is_followed_by_declaration(at + 1..after, is_macro),
            Some(Token::Symbol(b'[')) => is_macro && code.is_symbol(after + 1, b'['),
            None | Some(Token::Symbol(b'}')) => true,
            Some(Token::Symbol(b'~' | b'-') | Token::Literal | Token::Scope) => is_macro,
            _ => false,
        };
        is_unended.then(|| leave_out_of(after, at..after))
    }

    /// Whether what follows the call with the arguments `group` is another
    /// declaration, and not the end of this one: `Repo(int size) NOEXCEPT {`,
    /// `STACK_OF(X509) chain;`.
    fn is_followed_by_declaration(&self, group: Range<usize>, is_macro: bool) -> bool {
        let code = self.code;
        let next = code.text(group.end);
        if QUALIFIERS.contains(&next) && next != "const" || OPERATORS.contains(&next) {
            return false;
        }
        let words = Finder {
            at: group.end,
            ..*self
        }
        .words();
        let is_typed = words.before_type.is_some() || words.names.len() > 1;
        // `run()`, `point *run()`
        let is_call = words.names.len() == 1
            && matches!(
                code.token(words.end),
                Some(Token::Symbol(b'(' | b'*' | b'&'))
            );
        let is_start = self.next_after(&words) == Next::Start;
        let is_specified = SPECIFIERS.contains(&next) && next != "const";
        if is_macro {
            return is_typed || is_call || is_start || is_specified;
        }
        if self.state.is_in_class() {
            // `fields(name) int size;`
            return words.before_type == Some(0) && words.names.len() == 1;
        }
        let is_other = is_typed && !self.has_types_after(group);
        is_other || is_call || is_start || is_specified
    }

    /// Whether the parameters `group` are names whose types come after them:
    /// `main(argc, argv) int argc; char **argv; {`.
    fn has_types_after(&self, group: Range<usize>) -> bool {
        let code = self.code;
        let names = group.start + 1..group.end - 1;
        let are_names = names.clone().all(|at| {
            let is_even = (at - names.start).is_multiple_of(2);
            is_even && code.token(at) == Some(Token::Word) || !is_even && code.is_symbol(at, b',')
        });
        if names.is_empty() || !are_names {
            return false;
        }
        let mut at = group.end;
        while at < group.end + MAX_WORDS {
            match code.token(at) {
                None | Some(Token::Symbol(b'(' | b'{' | b'}')) => return false,
                Some(Token::Symbol(b';')) if code.is_symbol(at + 1, b'{') => return true,
                _ => at += 1,
            }
        }
        false
    }

    /// `LOOP(i < 4)` in `for (int i = 0; i < 4; i++) LOOP(i < 4) {`, and in
    /// `do LOOP(i < 4) {`.
    fn after_condition(&self) -> Vec<Change> {
        let (code, at) = (self.code, self.at);
        let after = code.after_arguments(at + 1);
        if !is_name(code, at) || !code.is_symbol(after, b'{') {
            return Vec::new();
        }
        let text = code.text(at);
        if is_macro_name(text) || text.starts_with("__") {
            return vec![leave_out(at..after)];
        }
        let is_call = after > at + 1;
        let ends = is_call.then(|| self.end_before(after)).flatten();
        ends.into_iter().collect()
    }

    /// A macro among the values of a list that stands for some of them, with
    /// their commas: `COUNTERS` in `{ COUNTERS {"end", 0} }`.
    fn among_values(&self) -> Option<Change> {
        let (code, at) = (self.code, self.at);
        let after = code.after_arguments(at + 1);
        let is_apart = match code.token(after)? {
            Token::Symbol(b'{') => code.starts_line(after),
            Token::Literal => !code.text(after).ends_with('"'),
            Token::Word => is_name(code, after),
            _ => false,
        };
        (is_apart && is_macro_name(code.text(at))).then(|| leave_out(at..after))
    }

    /// `SEQUENCE_END(name)` in `SEQUENCE(name) = { … } SEQUENCE_END(name)`,
    /// which has no `;`, and `PACKED` in `int values[] = { … } PACKED;`.
    fn after_value(&self) -> Vec<Change> {
        let (code, at) = (self.code, self.at);
        if !is_name(code, at) || QUALIFIERS.contains(&code.text(at)) {
            return Vec::new();
        }
        let is_in_block = self.state.is_in_block();
        // `if (ready) FOR_EACH(x) run(x);`
        if is_in_block && !self.state.has_value() {
            return self.end_before(at).into_iter().collect();
        }
        let after = code.after_arguments(at + 1);
        let goes_on = matches!(code.token(after), Some(Token::Symbol(_)));
        vec![Change::LeaveOut {
            tokens: at..after,
            target: at,
            ends: is_in_block && !goes_on,
        }]
    }

    /// Those between a `*`, or the body of a type, and the name declared.
    fn in_declarator(&self) -> Vec<Change> {
        let words = self.words();
        let left = match self.next_after(&words) {
            Next::Name => self.excess(&words, false, true),
            _ => Vec::new(),
        };
        self.leave_out_of_statement(left)
    }

    /// `WINAPI` in `void (WINAPI *run)(int)`, and in `typedef void (WINAPI
    /// run_t)(int);`, where it holds the `*`.
    fn calling_convention(&self, words: &Words) -> Option<Change> {
        let code = self.code;
        if let [convention, name] = words.names.as_slice()
            && convention.is_macro
            && !convention.has_arguments
            && convention.tokens.start == self.at
            && name.tokens.len() == 1
            && code.is_symbol(words.end, b')')
            && code.is_symbol(words.end + 1, b'(')
            && self.state.is_in_block_around()
        {
            return Some(Change::Write {
                tokens: self.at..self.at + 1,
                byte: b'*',
            });
        }
        let last = words
            .names
            .last()
            .filter(|_| code.is_symbol(words.end, b'*'))?;
        let mut name = words.end + 1;
        while code.text(name) == "const" {
            name += 1;
        }
        let is_function =
            is_name(code, name) && code.is_symbol(name + 1, b')') && code.is_symbol(name + 2, b'(');
        let are_macros = words.names.iter().all(|name| name.is_macro);
        (is_function && are_macros).then(|| leave_out(self.at..last.tokens.end))
    }

    /// Those of the parameter of a function.
    fn in_parameter(&self) -> Vec<Change> {
        let words = self.words();
        if let Some(found) = self.calling_convention(&words) {
            return vec![found];
        }
        let left = match self.next_after(&words) {
            Next::Name => self.excess(&words, true, true),
            Next::Declarator => self.excess(&words, true, false),
            _ => Vec::new(),
        };
        left.into_iter().map(leave_out).collect()
    }

    /// Leaves each of `left` out of the declaration being read.
    fn leave_out_of_statement(&self, left: Vec<Range<usize>>) -> Vec<Change> {
        let target = self.state.start_of_statement();
        let left_out = |tokens| leave_out_of(target, tokens);
        left.into_iter().map(left_out).collect()
    }

    /// Those of an argument, or of the first one of a template: `DEBUG_ARG` in
    /// `encode(pos DEBUG_ARG, 1)`, `(X509)` in the cast `(STACK_OF(X509) *)`.
    fn in_argument(&self) -> Vec<Change> {
        let code = self.code;
        let words = self.words();
        if let Some(found) = self.calling_convention(&words) {
            return vec![found];
        }
        if code.is_symbol(words.end, b'*') && !words.names.is_empty() {
            let mut after = words.end;
            while code.is_symbol(after, b'*') || code.text(after) == "const" {
                after += 1;
            }
            let left = if code.is_symbol(after, b')') || code.is_symbol(after, b'>') {
                self.excess(&words, true, false)
            } else {
                Vec::new()
            };
            return left.into_iter().map(leave_out).collect();
        }
        if !matches!(
            code.token(words.end),
            Some(Token::Symbol(b',' | b')' | b'>'))
        ) {
            return Vec::new();
        }
        // `(vector float) x`
        let before_type = &words.names[..words.before_type.unwrap_or(0)];
        let is_extra = |name: &&Name| name.is_macro && code.text(name.tokens.start).contains('_');
        let extra = words.names.iter().skip(1).filter(is_extra);
        let extra = extra.filter(|_| words.before_type.is_none());
        let left = before_type.iter().chain(extra);
        left.map(|name| leave_out(name.tokens.clone())).collect()
    }

    /// Those after the parameters of a function or the size of an array:
    /// `void run() NOEXCEPT;`, `int values[4] ALIGNED(16) = {};`.
    fn trailing(&self) -> Vec<Change> {
        let code = self.code;
        let is_array = self.state.closed == Some(Around::Index);
        let mut found: Vec<Range<usize>> = Vec::new();
        let mut at = self.at;
        while at < self.at + MAX_WORDS {
            let text = code.text(at);
            match code.token(at) {
                Some(Token::Word) if text == "try" => break,
                // `int values[4] __attribute__((aligned(16))) = {};`
                Some(Token::Word) if is_array && ATTRIBUTES.contains(&text) => {
                    found.push(at..code.after_arguments(at + 1));
                    at = code.after_arguments(at + 1);
                }
                Some(Token::Word) if QUALIFIERS.contains(&text) => {
                    at = code.after_arguments(at + 1);
                }
                Some(Token::Word) if is_name(code, at) => {
                    found.push(at..code.after_arguments(at + 1));
                    at = code.after_arguments(at + 1);
                }
                // `[[nodiscard]]`
                Some(Token::Symbol(b'[')) if code.after_group(at) > at => at = code.after_group(at),
                None
                | Some(Token::Symbol(b'{' | b'}' | b';' | b'=' | b':' | b',' | b'-' | b')')) => {
                    break;
                }
                Some(Token::Word) if !KEYWORDS.contains(&text) => {
                    return self.ending_with_body(found);
                }
                _ => return Vec::new(),
            }
        }
        if matches!(code.token(at), None | Some(Token::Symbol(b'}'))) {
            return self.ending_with_body(found);
        }
        // `int open(path) path_t path; {`
        let is_parameter = |name: &Range<usize>| {
            let text = code.text(name.start);
            (self.state.start_of_statement()..self.at).any(|at| code.text(at) == text)
        };
        if found.len() == 2 && is_parameter(&found[1]) {
            return Vec::new();
        }
        self.leave_out_of_statement(found)
    }

    /// Those of `found`, after the parameters of a function no `;` ends: the
    /// last one of the line is its body, as in `bool open() NOT_REACHED`, and
    /// the others are of the next declaration.
    fn ending_with_body(&self, mut found: Vec<Range<usize>>) -> Vec<Change> {
        let is_function = self.state.closed == Some(Around::Parameters);
        let is_next_line = |name: &Range<usize>| self.code.starts_line(name.start);
        if let Some(next) = found.iter().skip(1).position(is_next_line) {
            found.truncate(next + 1);
        }
        let body = found
            .pop()
            .filter(|body| is_function && self.is_macro(body));
        // Two bytes are written in its place.
        let Some(body) = body.filter(|body| self.code.text(body.start).len() > 1) else {
            return Vec::new();
        };
        let mut changes = self.leave_out_of_statement(found);
        changes.push(Change::Body(body));
        changes
    }

    /// The words the declaration here starts with.
    fn words(&self) -> Words {
        let code = self.code;
        let mut words = Words::default();
        let mut at = self.at;
        while at < self.at + MAX_WORDS {
            if at > self.at {
                at = code.after_other_branches(at);
            }
            let text = code.text(at);
            let is_word = code.token(at) == Some(Token::Word);
            let after = if is_word && SPECIFIERS.contains(&text) {
                words.is_explicit |= text == "explicit";
                words.is_typedef |= text == "typedef";
                // `extern "C"`
                let has_language = code.token(at + 1) == Some(Token::Literal);
                at + 1 + usize::from(text == "extern" && has_language)
            } else if is_word && ATTRIBUTES.contains(&text) {
                code.after_arguments(at + 1)
            } else if is_word && TYPE_WORDS.contains(&text) {
                words.before_type.get_or_insert(words.names.len());
                at + 1
            } else if is_word && TYPE_OPERATORS.contains(&text) {
                words.before_type.get_or_insert(words.names.len());
                code.after_arguments(at + 1)
            } else if is_word && TYPE_KEYWORDS.contains(&text) {
                words.before_type.get_or_insert(words.names.len());
                self.after_named_type(at + 1)
            } else if is_name(code, at) || code.token(at) == Some(Token::Scope) {
                let name = self.name(at, &words);
                let after = name.tokens.end;
                // `int Repo::*size`, `Repo::operator int()`
                if code.token(after - 1) == Some(Token::Scope) {
                    if code.text(after) == "operator" {
                        at = after;
                        break;
                    }
                    if code.is_symbol(after, b'*') {
                        break;
                    }
                }
                words.names.push(name);
                after
            } else if code.is_symbol(at, b'[') && code.is_symbol(at + 1, b'[') {
                // `[[nodiscard]]`
                code.after_group(at)
            } else {
                at
            };
            if after == at {
                break;
            }
            at = after;
        }
        words.end = at;
        words
    }

    /// The token after the type named after `struct` at token `at`.
    fn after_named_type(&self, at: usize) -> usize {
        let mut at = at;
        while ATTRIBUTES.contains(&self.code.text(at)) {
            at = self.code.after_arguments(at + 1);
        }
        if is_name(self.code, at) {
            self.code.after_path(at + 1)
        } else {
            at
        }
    }

    /// The name starting at token `start`, after the words `before`: with its
    /// path or, for a macro among the words of a declaration, its arguments.
    fn name(&self, start: usize, before: &Words) -> Name {
        let code = self.code;
        let first = usize::from(code.token(start) == Some(Token::Word));
        let end = code.after_path(start + first);
        // `Repo::operator int()`
        let operator = (start..end).find(|at| code.text(*at) == "operator");
        let end = operator.unwrap_or(end);
        let text = code.text(start);
        let after = code.after_arguments(end);
        // Whether the declaration has a type and a name already.
        let after_type = &before.names[before.before_type.unwrap_or(0)..];
        let of_type = after_type.iter().filter(|name| !name.is_macro).count();
        let has_type = before.before_type.is_some() || self.follows_type();
        let is_whole =
            of_type + usize::from(has_type) > 1 || is_assembly(text) && !before.names.is_empty();
        let has_type = has_type || of_type > 0;
        // `int __size() NOEXCEPT {`, and not `int __init run() {`
        let is_function = has_type && !is_whole && after > end && self.ends_declaration(after);
        let is_macro =
            end == start + 1 && (is_macro_name(text) || text.starts_with("__") && !is_function);
        // `typedef list_of(item_t) items_t;`
        let is_type = (before.is_typedef || self.state.is_in_class())
            && of_type == 0
            && !has_type
            && is_name(code, after)
            && !is_macro_name(code.text(after))
            && !QUALIFIERS.contains(&code.text(after))
            && code.is_symbol(after + 1, b';');
        let is_attribute = is_macro && (is_whole || self.goes_on(after, has_type));
        let has_arguments = after > end && (is_attribute || is_type);
        Name {
            tokens: start..if has_arguments { after } else { end },
            has_arguments,
            is_macro,
        }
    }

    /// Whether what is before the declaration here is its type.
    fn follows_type(&self) -> bool {
        let last = self.state.last.map_or("", |last| self.code.text(last));
        self.state.follows_type()
            || !self.state.starts_statement()
                && self.state.is_in_block()
                && matches!(last, "*" | "&")
    }

    /// Whether nothing but macros and qualifiers is between the token `at` and
    /// the end of a declaration, or the body of a function.
    fn ends_declaration(&self, at: usize) -> bool {
        let code = self.code;
        let mut at = at;
        while code.token(at) == Some(Token::Word)
            && (is_macro_name(code.text(at)) || QUALIFIERS.contains(&code.text(at)))
        {
            at = code.after_arguments(at + 1);
        }
        matches!(
            code.token(at),
            Some(Token::Symbol(b'{' | b';' | b':' | b'='))
        )
    }

    /// Whether the words of a declaration, which `has_type` already or not, go
    /// on at token `at`, after a macro and its arguments: `STACK_OF(X509)
    /// *chain`, and not `REG(x) &= 1` nor `int __size() const`.
    fn goes_on(&self, at: usize, has_type: bool) -> bool {
        match self.code.token(at) {
            Some(Token::Word) => {
                let text = self.code.text(at);
                !QUALIFIERS.contains(&text) && !OPERATORS.contains(&text)
                    || text == "const" && !has_type
            }
            Some(Token::Symbol(b'*' | b'&')) => {
                let next = self.code.token(at + 1);
                !matches!(next, Some(Token::Symbol(b'=' | b'&')))
            }
            None | Some(Token::Symbol(b'~' | b'}') | Token::Scope) => true,
            _ => false,
        }
    }

    fn next_after(&self, words: &Words) -> Next {
        let code = self.code;
        let after = words.end + 1;
        match code.token(words.end) {
            None | Some(Token::Symbol(b'}' | b'~')) => Next::Start,
            Some(Token::Symbol(b'*' | b'&')) => Next::Declarator,
            Some(Token::Symbol(b'=')) if code.is_symbol(after, b'=') => Next::Expression,
            Some(Token::Symbol(b'(' | b';' | b'=' | b',' | b'[' | b'{' | b')' | b':')) => {
                Next::Name
            }
            Some(Token::Word) if code.text(words.end) == "operator" => {
                // `operator bool()` gives its type.
                let is_conversion = matches!(code.token(after), Some(Token::Word | Token::Scope))
                    && !matches!(code.text(after), "new" | "delete" | "co_await");
                if is_conversion {
                    Next::Start
                } else {
                    Next::Declarator
                }
            }
            Some(Token::Word) if STARTS.contains(&code.text(words.end)) => Next::Start,
            _ => Next::Expression,
        }
    }

    /// Whether the function starting with `words` is a constructor, which has
    /// no type: `API Repo(int size) : size_(size) {`, `Repo::Repo(int size)`.
    fn is_constructor(&self, words: &Words) -> bool {
        let code = self.code;
        if !code.is_symbol(words.end, b'(') || self.state.around() != Around::Declarations {
            return false;
        }
        let of_own_class = words.names.last().is_some_and(|name| {
            let end = name.tokens.end;
            name.tokens.len() > 2 && code.text(end - 1) == code.text(end - 3)
        });
        let mut after = code.after_group(words.end);
        while code.token(after) == Some(Token::Word) {
            after = code.after_arguments(after + 1);
        }
        words.is_explicit || of_own_class || code.is_symbol(after, b':')
    }

    /// The names among `words` that are neither the type nor the name of the
    /// declaration, those of these it needs being told. One that is a type and
    /// has arguments leaves these out.
    fn excess(&self, words: &Words, needs_type: bool, needs_name: bool) -> Vec<Range<usize>> {
        let names = &words.names;
        let (before, after) = names.split_at(words.before_type.unwrap_or(0));
        let mut left: Vec<&Name> = after.iter().collect();
        let needs_type = needs_type && words.before_type.is_none();
        if needs_name && let Some(at) = declared_among(&left, needs_type) {
            left.remove(at);
        }
        let mut arguments = None;
        if needs_type && let Some(at) = self.type_among(&left, needs_name) {
            let kept = left.remove(at);
            let Range { start, end } = kept.tokens;
            arguments = kept.has_arguments.then_some(start + 1..end);
        }
        // `COMMON_FIELDS }`, whose `;` is its own.
        let is_end = matches!(self.code.token(words.end), None | Some(Token::Symbol(b'}')));
        let is_whole = is_end && self.state.around() == Around::Declarations;
        if !needs_type && !needs_name && words.before_type.is_none() && !is_whole {
            left.retain(|name| name.is_macro);
        }
        let left = before.iter().chain(left);
        let left = left.flat_map(|name| self.around_parameters(name));
        left.chain(arguments).collect()
    }

    /// The tokens of the macro `name` but the parameters it is given:
    /// `P_(` and `)` in `int open P_((const char *path, int flags));`.
    fn around_parameters(&self, name: &Name) -> impl Iterator<Item = Range<usize>> {
        let code = self.code;
        let Range { start, end } = name.tokens;
        let (first, last) = (start + 2, end - 1);
        let holds_one = name.has_arguments
            && start > self.at
            && code.is_symbol(first, b'(')
            && code.after_group(first) == last;
        let is_value = |at: usize| code.token(at) == Some(Token::Literal);
        let is_kept = holds_one && !(first..last).any(is_value);
        let before = start..if is_kept { first } else { end };
        std::iter::once(before).chain(is_kept.then_some(last..end))
    }

    /// Which of the names `left` is the type.
    fn type_among(&self, left: &[&Name], has_name: bool) -> Option<usize> {
        let other = left.iter().rposition(|name| !name.is_macro);
        // `BOOL WINAPI open(`, `API BOOL *open(`
        let is_type = |name: &&Name| !self.code.text(name.tokens.start).starts_with("__");
        let found = if has_name {
            left.iter().position(is_type)
        } else {
            left.iter().rposition(is_type)
        };
        other.or(found).or(left.len().checked_sub(1))
    }
}

/// Which of the names `left` is the one declared: the last one, unless it is a
/// macro and another one is not. `has_type` tells whether one of them is the
/// type.
fn declared_among(left: &[&Name], has_type: bool) -> Option<usize> {
    let last = left.len().checked_sub(1)?;
    let mut others = left.iter().enumerate().filter(|(_, name)| !name.is_macro);
    let Some((other, _)) = others.next_back() else {
        return Some(last);
    };
    // `Repo OPEN`, and not `API open`
    let is_type = has_type && others.next().is_none() && other < last;
    Some(if is_type && !left[last].has_arguments {
        last
    } else {
        other
    })
}
