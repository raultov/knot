//! The text the C and C++ grammars are given, and what tells one language
//! from the other in a header.
//!
//! What the grammars cannot read, the macros ([`super::macros`]) and some
//! conditionals of the preprocessor ([`super::conditionals`]), is replaced by
//! spaces: the positions of the tree are those of the source.

use std::borrow::Cow;
use std::ops::Range;

use super::conditionals::Conditionals;
use super::gaps;
use super::macros::{self, ACCESS_WORDS, Change};
use super::state::{State, after_operator};
use super::tokens::{Code, Directive, Token, comments_in, word_of};

/// The text to give the grammar for a file, of the same length.
pub(crate) struct Text<'s> {
    pub text: Cow<'s, str>,
    /// The code that is not in it.
    pub left_out: Vec<LeftOut>,
    /// The definitions of macros that are not in it, as a text of their own of
    /// the same length: those in the middle of a statement or of a list.
    pub directives: Option<String>,
}

/// A macro the grammar is not given, or other code.
#[derive(Debug)]
pub(crate) struct LeftOut {
    /// Its name and its arguments, or only these for one that is a type.
    pub bytes: Range<usize>,
    /// Where the declaration it is on starts. One of an expression or of a
    /// directive is on none.
    pub target: usize,
}

/// The text to give the grammar for `source`, which is C++ or C.
pub(crate) fn text_to_parse(source: &str, is_cpp: bool) -> Text<'_> {
    let (code, assembler) = Code::of(source).without_assembler();
    let code = Code { is_cpp, ..code };
    let mut state = State::default();
    let mut conditionals = Conditionals::of(&code);
    let mut changed = Changed {
        code: &code,
        found: Vec::new(),
        written: Vec::new(),
        left_out: vec![false; code.tokens.len()],
        ends: vec![false; code.tokens.len()],
    };
    for at in 0..code.tokens.len() {
        conditionals.read_before(at, &mut state);
        if changed.ends[at] {
            state.end_statement();
        }
        if !changed.left_out[at] {
            let mut changes = gaps::changes_at(&code, at, &state);
            if changes.is_empty() {
                changes = macros::changes_at(&code, at, &state);
            }
            for change in changes {
                if changed.add(change) {
                    state.end_statement();
                }
            }
        }
        if !changed.left_out[at] {
            state.read(&code, at);
        }
    }
    conditionals.read_before(code.tokens.len(), &mut state);

    let Changed {
        found: mut left_out,
        written,
        ..
    } = changed;
    let mut text = source.as_bytes().to_vec();
    for found in &left_out {
        blank(&mut text[found.bytes.clone()]);
    }
    for bytes in assembler {
        blank(&mut text[bytes]);
    }
    for (at, byte) in written {
        text[at] = byte;
    }
    let misplaced = conditionals.misplaced;
    for bytes in conditionals.blanked.iter().chain(&misplaced) {
        blank(&mut text[bytes.clone()]);
    }
    for (directive, bytes, _) in &code.directives {
        write_directive(&mut text, *directive, bytes, source);
    }
    left_out.extend(conditionals.unread.into_iter().map(|bytes| LeftOut {
        target: bytes.start,
        bytes,
    }));
    // Whole tokens were replaced by spaces.
    let text = String::from_utf8(text).map_or(Cow::Borrowed(source), Cow::Owned);
    Text {
        text,
        left_out,
        directives: definitions_among(&misplaced, &code),
    }
}

/// Writes in `text` what its grammar can read of the directive at `bytes` of
/// `source`.
fn write_directive(text: &mut [u8], directive: Directive, bytes: &Range<usize>, source: &str) {
    let line = &source[bytes.clone()];
    let left_out = match directive {
        Directive::Other if word_of(line) == "define" => comments_in(line),
        Directive::If | Directive::Else => arguments_of_has(line),
        _ => Vec::new(),
    };
    for part in left_out {
        blank_in_directive(&mut text[bytes.start + part.start..bytes.start + part.end]);
    }
    if matches!(directive, Directive::If | Directive::Else) {
        write_operators(&mut text[bytes.clone()], line);
    }
}

/// The text with nothing but the definitions of macros among the directives
/// `misplaced`, and the comments: none without any.
fn definitions_among(misplaced: &[Range<usize>], code: &Code<'_>) -> Option<String> {
    let source = code.source;
    let is_definition = |bytes: &&Range<usize>| word_of(&source[(*bytes).clone()]) == "define";
    let mut definitions = misplaced.iter().filter(is_definition).peekable();
    definitions.peek()?;
    let mut text = source.as_bytes().to_vec();
    let tokens = code.tokens.iter().map(|(_, bytes)| bytes);
    for bytes in tokens.chain(code.directives.iter().map(|(_, bytes, _)| bytes)) {
        blank(&mut text[bytes.clone()]);
    }
    for bytes in definitions {
        text[bytes.clone()].copy_from_slice(source[bytes.clone()].as_bytes());
        write_directive(&mut text, Directive::Other, bytes, source);
    }
    String::from_utf8(text).ok()
}

/// Replaces `bytes` by spaces, line breaks aside.
fn blank(bytes: &mut [u8]) {
    for byte in bytes {
        if !matches!(byte, b'\n' | b'\r') {
            *byte = b' ';
        }
    }
}

/// Replaces `bytes`, some of a directive, by spaces, and has it go on after
/// each line break in them.
fn blank_in_directive(bytes: &mut [u8]) {
    blank(bytes);
    for at in 1..bytes.len() {
        let is_break =
            bytes[at] == b'\n' || bytes[at] == b'\r' && bytes.get(at + 1) == Some(&b'\n');
        if is_break && bytes[at - 1] == b' ' {
            bytes[at - 1] = b'\\';
        }
    }
}

/// Writes the operators of the condition `line` that are words as signs:
/// `#if defined(A) or defined(B)`.
fn write_operators(text: &mut [u8], line: &str) {
    let code = Code::of(line.trim_start_matches('#'));
    let start = line.len() - code.source.len();
    for at in 0..code.tokens.len() {
        let sign = match code.text(at) {
            "or" => "||",
            "and" => "&& ",
            "not" => "!  ",
            _ => continue,
        };
        let bytes = code.bytes(at);
        text[start + bytes.start..start + bytes.end].copy_from_slice(sign.as_bytes());
    }
}

/// What the condition `line` asks about a file or an attribute, which the
/// grammars cannot read: `<optional>` in `#if __has_include(<optional>)`.
fn arguments_of_has(line: &str) -> Vec<Range<usize>> {
    let of_one = |(at, _): (usize, &str)| {
        let asked = &line[at..];
        let after = asked.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_');
        let arguments = after.trim_start().strip_prefix('(')?;
        let start = line.len() - arguments.len();
        Some(start..start + arguments.find(')')?)
    };
    line.match_indices("__has_").filter_map(of_one).collect()
}

/// What is changed in a text.
struct Changed<'a> {
    code: &'a Code<'a>,
    found: Vec<LeftOut>,
    /// The bytes written in place of others.
    written: Vec<(usize, u8)>,
    /// Whether each token is left out.
    left_out: Vec<bool>,
    /// Whether the statement before each token ends there.
    ends: Vec<bool>,
}

impl Changed<'_> {
    /// Adds `change`, and gives whether the statement read ends with it.
    fn add(&mut self, change: Change) -> bool {
        let start_of = |at: usize| {
            let token = self.code.tokens.get(at);
            token.map_or(self.code.source.len(), |(_, bytes)| bytes.start)
        };
        let (tokens, target, ends) = match change {
            Change::LeaveOut {
                tokens,
                target,
                ends,
            } => {
                if ends {
                    self.written.push((start_of(tokens.start), b';'));
                }
                (tokens, target, ends)
            }
            Change::End(before) => {
                self.ends[before] = true;
                self.written.push((start_of(before) - 1, b';'));
                return false;
            }
            Change::Body(tokens) => {
                let start = start_of(tokens.start);
                self.written.extend([(start, b'{'), (start + 1, b'}')]);
                (tokens.clone(), tokens.start, true)
            }
            Change::Untyped { tokens, declared } => {
                // `main(argc)` → `main x    `
                let bytes = start_of(tokens.start)..self.code.bytes(tokens.end - 1).end;
                let written = self.code.source.as_bytes()[bytes.clone()].iter();
                let written = bytes.clone().zip(written);
                let written = written.filter(|(_, byte)| !matches!(byte, b'\n' | b'\r'));
                self.written.extend(written.map(|(at, _)| (at, b' ')));
                self.written.push((start_of(tokens.start + 1), b'x'));
                self.left_out[declared].fill(true);
                return false;
            }
            Change::Write { tokens, byte } => {
                // `operator ()` is one word.
                let start = self.code.bytes(tokens.start - 1).end;
                let end = self.code.bytes(tokens.end - 1).end;
                let fills = byte == b'_';
                let start = if fills { start } else { start_of(tokens.start) };
                let written =
                    (start..end).map(|at| (at, if at == start || fills { byte } else { b' ' }));
                self.written.extend(written);
                return false;
            }
        };
        if tokens.is_empty() {
            return false;
        }
        self.left_out[tokens.clone()].fill(true);
        let bytes = start_of(tokens.start)..self.code.bytes(tokens.end - 1).end;
        // A macro is on the declaration it is next to.
        let between = self.code.source.get(bytes.end..start_of(target));
        let is_apart = between.is_some_and(has_blank_line);
        let target = if is_apart {
            bytes.start
        } else {
            start_of(target)
        };
        self.found.push(LeftOut { bytes, target });
        ends
    }
}

/// Whether a line of `text`, neither the first one nor the last one, is blank.
fn has_blank_line(text: &str) -> bool {
    let lines: Vec<&str> = text.split('\n').collect();
    let inner = lines.get(1..lines.len() - 1).unwrap_or_default();
    inner.iter().any(|line| line.trim().is_empty())
}

/// Whether the header `source` holds C++, by the words and the signs C has no
/// use for. Those of a comment or of a string tell nothing, and C may name
/// something `class`, `template` or `final`.
pub(crate) fn is_cpp_header(source: &str) -> bool {
    let code = Code::of(source);
    let mut state = State::default();
    (0..code.tokens.len()).any(|at| {
        let is_cpp = is_of_cpp(&code, at, &state);
        state.read(&code, at);
        is_cpp
    })
}

/// Whether C has no use for the token `at`, `state` being what precedes it.
fn is_of_cpp(code: &Code<'_>, at: usize, state: &State) -> bool {
    let is_word = |at: usize| code.token(at) == Some(Token::Word);
    // The token before the first one is none of the file.
    let before = at.checked_sub(1).unwrap_or(usize::MAX);
    let follows_parameters = || code.is_symbol(before, b')') || code.text(before) == "const";
    match code.token(at) {
        // And not those of `asm("" ::: "memory")`.
        Some(Token::Scope) => is_word(before) || is_word(at + 1),
        // `void run(const Repo &repo);`
        Some(Token::Symbol(b'&')) => {
            let after = at + 1 + usize::from(code.is_symbol(at + 1, b'&'));
            let is_last = matches!(
                code.token(after + 1),
                Some(Token::Symbol(b',' | b')' | b'='))
            );
            let is_type = is_word(before) || code.is_symbol(before, b'*');
            state.is_in_parameters() && is_type && is_word(after) && is_last
        }
        // `int open(int mode = 0);`
        Some(Token::Symbol(b'=')) => {
            let is_name = is_word(before) && before > 0;
            let follows_type = || is_word(before - 1) || code.is_symbol(before - 1, b'*');
            state.is_in_declaration() && is_name && follows_type()
        }
        // `struct point { int size() { … } };`
        Some(Token::Symbol(b'{')) => state.is_in_class() && state.opens_function(code),
        Some(Token::Word) => match code.text(at) {
            "class" => {
                (is_word(at + 1) || code.is_symbol(at + 1, b'[')) && code.text(before) != "struct"
            }
            "namespace" => is_word(at + 1) || code.is_symbol(at + 1, b'{'),
            "template" | "static_cast" | "reinterpret_cast" | "const_cast" | "dynamic_cast" => {
                code.is_symbol(at + 1, b'<')
            }
            "virtual" => is_word(at + 1) || code.is_symbol(at + 1, b'~'),
            "using" | "constexpr" => is_word(at + 1),
            "extern" => code.text(at + 1) == "\"C++\"",
            "nullptr" => true,
            "noexcept" | "override" | "final" => follows_parameters(),
            // `point &operator=(const point &);`
            "operator" => {
                let is_type =
                    is_word(before) || code.is_symbol(before, b'&') || code.is_symbol(before, b'*');
                let is_sign = matches!(code.token(at + 1), Some(Token::Symbol(_)));
                is_type && is_sign && code.is_symbol(after_operator(code, at), b'(')
            }
            word if ACCESS_WORDS.contains(&word) => {
                code.is_symbol(at + 1, b':') && state.starts_statement()
            }
            _ => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests;
