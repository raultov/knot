//! The arguments of a macro that are no expressions: `va_arg(list, char *)`,
//! `REDUCE(a, b, +)`, `LIST(FIRST, , SECOND)`, `CHECK(ptr, return)`.
//!
//! The grammars read a macro as a function. These are left out of what they
//! are given, each with a comma.

use std::ops::Range;

use super::macros::{KEYWORDS, OPERATORS, SPECIFIERS, TYPE_KEYWORDS, is_macro_name, is_name};
use super::state::{Around, State};
use super::tokens::{Code, TYPE_WORDS, Token};

/// The types of the C library the grammars know, which they read as no value.
const KNOWN_TYPES: [&str; 20] = [
    "char64_t",
    "charptr_t",
    "int16_t",
    "int32_t",
    "int64_t",
    "int8_t",
    "intptr_t",
    "max_align_t",
    "nullptr_t",
    "ptrdiff_t",
    "size_t",
    "ssize_t",
    "uint16_t",
    "uint32_t",
    "uint64_t",
    "uint8_t",
    "uintptr_t",
    "wchar_t",
    "char8_t",
    "char16_t",
];

/// The words a statement starts with that is no expression.
const STATEMENTS: [&str; 11] = [
    "break", "case", "continue", "do", "else", "for", "goto", "if", "return", "switch", "while",
];

/// The words before a call that are not the type of what is declared.
const BEFORE_CALL: [&str; 11] = [
    "and",
    "case",
    "co_await",
    "co_return",
    "co_yield",
    "do",
    "else",
    "not",
    "or",
    "return",
    "throw",
];

/// What the grammars know to take a type.
const TAKES_TYPE: [&str; 6] = [
    "_Alignof",
    "_Generic",
    "__alignof",
    "__alignof__",
    "_alignof",
    "offsetof",
];

/// The arguments opened by the `(` at token `open` that no expression can be,
/// each with a comma. Those of a function being declared are none.
pub(super) fn unreadable(code: &Code<'_>, open: usize, state: &State) -> Vec<Range<usize>> {
    let end = code.after_group(open);
    let is_known = end > open && end <= code.tokens.len();
    if !is_known || !is_call(code, end, state) {
        return Vec::new();
    }
    let arguments = arguments(code, open + 1..end - 1);
    if is_read_as_type(code, end, state) {
        return all_but_a_name(code, open + 1..end - 1, &arguments);
    }
    let mut left_out: Vec<Range<usize>> = Vec::new();
    // The comma after the last argument kept.
    let mut last_comma = None;
    for (index, argument) in arguments.iter().enumerate() {
        let is_last = index + 1 == arguments.len();
        if arguments.len() > 1 && argument.is_empty() || is_unreadable(code, argument.clone()) {
            let end = argument.end + usize::from(!is_last);
            left_out.push(argument.start..end);
            if is_last {
                left_out.extend(last_comma.map(|comma| comma..comma + 1));
            }
        } else {
            last_comma = (!is_last).then_some(argument.end);
        }
    }
    left_out.retain(|tokens| !tokens.is_empty());
    left_out
}

/// Whether what was read is read, in C, as the type of what the brackets
/// closed before the token `end` hold: `TEST(suite, name) {`,
/// `static TASK(run, data);`, `TABLE(point, names) = {`.
fn is_read_as_type(code: &Code<'_>, end: usize, state: &State) -> bool {
    let is_statement = state.last == Some(state.start_of_statement());
    !code.is_cpp
        && state.around() == Around::Declarations
        && match code.token(end) {
            Some(Token::Symbol(b';')) => !is_statement,
            Some(Token::Symbol(b'{' | b'=')) => true,
            _ => false,
        }
}

/// The `tokens` of brackets, without the first of the `arguments` in them that
/// is a name.
fn all_but_a_name(
    code: &Code<'_>,
    tokens: Range<usize>,
    arguments: &[Range<usize>],
) -> Vec<Range<usize>> {
    let is_one = |argument: &&Range<usize>| argument.len() == 1 && is_name(code, argument.start);
    let left_out = match arguments.iter().find(is_one) {
        Some(name) => vec![tokens.start..name.start, name.end..tokens.end],
        None => vec![tokens],
    };
    left_out
        .into_iter()
        .filter(|tokens| !tokens.is_empty())
        .collect()
}

/// Whether the brackets opened after what was read, and closed before the token
/// `end`, are those of a call, and not of a function being declared nor of a
/// condition.
fn is_call(code: &Code<'_>, end: usize, state: &State) -> bool {
    let Some(name) = state.last.filter(|last| is_name(code, *last)) else {
        return false;
    };
    let text = code.text(name);
    if TAKES_TYPE.contains(&text) {
        return false;
    }
    if state.around() == Around::Declarations {
        // `MODULE(name, 1);`, `DEFINE(struct point, origin) {`
        let is_constructor = state.is_name_of_class(code, text);
        let is_macro = is_macro_name(text) && !is_constructor || !state.is_in_class();
        let is_whole = matches!(code.token(end), Some(Token::Symbol(b';' | b'{' | b'=')));
        let mut before = state.start_of_statement()..name;
        let is_first = before.all(|word| SPECIFIERS.contains(&code.text(word)));
        return is_first && is_macro && is_whole;
    }
    if state.around() == Around::Parameters {
        return false;
    }
    if state.around() != Around::Statements || state.has_value() {
        return true;
    }
    // `Repo repo(path)`, `char *open(int);`
    let mut start = name;
    while start >= 2 && code.token(start - 1) == Some(Token::Scope) {
        start -= 2;
    }
    if start <= state.start_of_statement() {
        return true;
    }
    match code.token(start - 1) {
        Some(Token::Word) => BEFORE_CALL.contains(&code.text(start - 1)),
        Some(Token::Symbol(b'*' | b'&')) => false,
        Some(Token::Symbol(b'>')) => start > 1 && code.is_symbol(start - 2, b'-'),
        _ => true,
    }
}

/// The arguments among `tokens`, without the commas between them.
pub(super) fn arguments(code: &Code<'_>, tokens: Range<usize>) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut start = tokens.start;
    let mut at = tokens.start;
    while at < tokens.end {
        if code.is_symbol(at, b',') {
            found.push(start..at);
            start = at + 1;
        }
        at = after(code, at, tokens.start);
    }
    found.push(start..tokens.end);
    found
}

/// The token after the one `at`, or after the group or the template arguments
/// it opens. `start` is the first one there is.
fn after(code: &Code<'_>, at: usize, start: usize) -> usize {
    let end = match code.token(at) {
        Some(Token::Symbol(b'(' | b'[' | b'{')) => code.after_group(at),
        Some(Token::Symbol(b'<')) if at > start && code.token(at - 1) == Some(Token::Word) => {
            code.after_template(at).unwrap_or(at)
        }
        _ => at,
    };
    end.max(at + 1)
}

/// Whether the grammars can read no expression in `argument`.
fn is_unreadable(code: &Code<'_>, argument: Range<usize>) -> bool {
    let Range { start, end } = argument;
    if argument.is_empty() || code.is_symbol(start, b'[') || code.is_symbol(start, b'{') {
        return false;
    }
    // `FIND(list, .size)`
    if code.is_symbol(start, b'.') && code.token(start + 1) == Some(Token::Word) {
        return true;
    }
    // `(return run(a);)`, `(const char *path, int flags)`, `()`
    if code.is_symbol(start, b'(') && code.after_group(start) == end {
        let parts = arguments(code, start + 1..end - 1);
        return parts.len() == 1 && parts[0].is_empty()
            || parts.into_iter().any(|part| is_unreadable(code, part));
    }
    let is_operator = |at: usize| matches!(code.token(at), Some(Token::Symbol(_)));
    if (start..end).all(is_operator) && !code.is_symbol(start, b'(') {
        // `...`
        return !code.is_symbol(start, b'.');
    }
    // `Repo *`
    if end > start + 1 && (code.is_symbol(end - 1, b'*') || code.is_symbol(end - 1, b'&')) {
        return true;
    }
    if STATEMENTS.contains(&code.text(start)) {
        return true;
    }
    let mut at = start;
    let mut before = None;
    while at < end {
        if code.is_symbol(at, b';') || is_type(code, at, start) {
            return true;
        }
        let next = after(code, at, start);
        let is_value = match code.token(at) {
            Some(Token::Word) => {
                let text = code.text(at);
                let is_followed = before == Some(true)
                    && !OPERATORS.contains(&text)
                    // Left out on its own: `encode(pos DEBUG_ARG, 1)`.
                    && !(is_macro_name(text) && next == end);
                if is_followed {
                    return true;
                }
                !KEYWORDS.contains(&text) && !SPECIFIERS.contains(&text)
            }
            Some(Token::Literal) => {
                let is_string = code.text(at).ends_with('"');
                if before == Some(true) && !is_string {
                    return true;
                }
                !is_string
            }
            // A lambda, `[this](int a) -> const Repo & {}`, holds all it needs.
            Some(Token::Symbol(b'[')) if before != Some(true) => return false,
            // `(int) a` and `run(a) b`
            Some(Token::Symbol(b'(' | b'[' | b'{')) => before == Some(true),
            Some(Token::Symbol(b'<')) => next > at + 1,
            _ => false,
        };
        before = Some(is_value);
        at = next;
    }
    false
}

/// Whether the token `at` of an argument starting at token `start` is a word
/// of a type or of a declaration, and not the start of an expression: `int(a)`.
fn is_type(code: &Code<'_>, at: usize, start: usize) -> bool {
    let text = code.text(at);
    let is_word = TYPE_WORDS.contains(&text)
        || KNOWN_TYPES.contains(&text)
        || TYPE_KEYWORDS.contains(&text)
        || matches!(
            text,
            "const" | "volatile" | "static" | "inline" | "extern" | "register" | "typedef"
        );
    if !is_word || code.token(at) != Some(Token::Word) {
        return false;
    }
    let before = if at > start { code.text(at - 1) } else { "" };
    // `new int[2]`, `event->class`, `std::size_t(1)`
    !matches!(
        before,
        "new" | "sizeof" | "alignof" | "." | ">" | "::" | "delete"
    ) && !matches!(code.token(at + 1), Some(Token::Symbol(b'(' | b'{')))
}
