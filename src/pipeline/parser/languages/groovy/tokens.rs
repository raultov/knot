//! A Groovy file as the words, the literals and the symbols its parser reads.
//!
//! Comments and the text of strings are left out: neither the words of a
//! GroovyDoc nor the braces of a text block are code (issue #228). What a
//! string interpolates (`"${name()}"`) is code, and is read apart.
//!
//! A Gradle build file in Kotlin is read here too, so that it says what one in
//! Groovy does (issue #309): only the [`Language`] of the two differs.

use std::ops::Range;
use std::path::Path;

use crate::pipeline::parser::comments::comment_length;
use crate::pipeline::parser::utils::is_capitalized;

/// How many tokens a list of type arguments may have.
const MAX_TYPE_ARGUMENTS: usize = 256;

/// How deep strings may be interpolated in one another.
const MAX_INTERPOLATION_DEPTH: usize = 16;

/// How many brackets are looked through for the one a `)` or a `]` closes.
const MAX_UNCLOSED: usize = 64;

/// The symbols of several characters, the longest first. `>>` is none, since
/// it closes two lists of type arguments.
const SYMBOLS: [&str; 34] = [
    "==~", "<=>", "...", "..<", "**=", "<<=", "??.", "->", "?.", "*.", ".&", ".@", "::", "==",
    "!=", "=~", "<=", ">=", "&&", "||", "++", "--", "+=", "-=", "*=", "/=", "%=", "|=", "&=", "^=",
    "?:", "?=", "..", "<<",
];

/// The language of a build file, which tells what its strings and its comments
/// hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Language {
    Groovy,
    Kotlin,
}

impl Language {
    pub(crate) fn of(file: &Path) -> Self {
        match file.extension() {
            Some(extension) if extension == "kts" => Self::Kotlin,
            _ => Self::Groovy,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// A name, between backticks or not, or a keyword.
    Word,
    Number,
    /// A string or a pattern, whole.
    Text,
    Symbol,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Token<'s> {
    pub(super) kind: Kind,
    pub(super) text: &'s str,
    /// The byte of the source it starts at.
    pub(super) at: usize,
    /// The line it starts on, the first one being 1.
    pub(crate) line: usize,
    /// Whether it is the first of its line.
    pub(crate) starts_line: bool,
}

impl Token<'_> {
    pub(super) fn end(&self) -> usize {
        self.at + self.text.len()
    }

    /// The line it ends on: a text block spans several.
    pub(super) fn end_line(&self) -> usize {
        self.line + self.text.matches('\n').count()
    }

    pub(crate) fn is(&self, symbol: &str) -> bool {
        self.kind == Kind::Symbol && self.text == symbol
    }

    pub(super) fn is_word(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text == word
    }

    pub(crate) fn is_opening(&self) -> bool {
        self.kind == Kind::Symbol && matches!(self.text, "(" | "[" | "{")
    }

    /// What a string holds, as it is written: what it interpolates included,
    /// but its own quotes without what escapes them. None for a pattern.
    pub(crate) fn literal(&self) -> Option<String> {
        let text = (self.kind == Kind::Text).then_some(self.text)?;
        let quote = ["\"", "'"].into_iter().find(|q| text.starts_with(q))?;
        let triple = quote.repeat(3);
        if let Some(text) = text.strip_prefix(&triple) {
            return Some(text.strip_suffix(&triple)?.trim().to_string());
        }
        let text = text.strip_prefix(quote)?.strip_suffix(quote)?;
        Some(text.replace(&format!("\\{quote}"), quote))
    }
}

/// Code read whole: a file, or what a string interpolates.
#[derive(Debug, Default)]
pub(crate) struct Code<'s> {
    pub(crate) tokens: Vec<Token<'s>>,
    /// For each token being a bracket, the index of the one it goes with.
    pairs: Vec<Option<usize>>,
}

impl<'s> Code<'s> {
    fn of(tokens: Vec<Token<'s>>) -> Self {
        let pairs = pairs(&tokens);
        Self { tokens, pairs }
    }

    /// The code of `source`, a file, without what its strings interpolate.
    pub(crate) fn of_file(source: &'s str, language: Language) -> Self {
        let tokens = Reader::of(source, language).code(false);
        Self::of(tokens.unwrap_or_default())
    }

    pub(crate) fn get(&self, index: usize) -> Option<&Token<'s>> {
        self.tokens.get(index)
    }

    /// Whether the token at `index` is `symbol`.
    pub(crate) fn is(&self, index: usize, symbol: &str) -> bool {
        self.get(index).is_some_and(|token| token.is(symbol))
    }

    /// The word at `index`, without the backticks it may be between.
    pub(crate) fn word(&self, index: usize) -> Option<&'s str> {
        self.get(index)
            .filter(|token| token.kind == Kind::Word)
            .map(|token| token.text.trim_matches('`'))
    }

    /// The word at `index` when it is on the line of the token before it.
    pub(crate) fn word_beside(&self, index: usize) -> Option<&'s str> {
        self.word(index).filter(|_| !self.tokens[index].starts_line)
    }

    pub(crate) fn before(&self, index: usize) -> Option<&Token<'s>> {
        self.get(index.checked_sub(1)?)
    }

    /// Where what the bracket at `index` opens ends: the index of the one
    /// closing it, or the number of tokens when none does.
    pub(crate) fn closing(&self, index: usize) -> usize {
        self.pairs
            .get(index)
            .copied()
            .flatten()
            .unwrap_or(self.tokens.len())
    }

    /// The index of the bracket the one at `index` closes.
    pub(super) fn opening(&self, index: usize) -> Option<usize> {
        self.pairs.get(index).copied().flatten()
    }

    /// The index after the token at `index`, or after what it opens: a
    /// bracket, or the type arguments of `Map<K, V>`.
    pub(crate) fn after(&self, index: usize) -> usize {
        match self.get(index) {
            Some(token) if token.is_opening() => self.closing(index) + 1,
            Some(token) if token.is("<") && self.follows_type(index) => {
                self.after_type_arguments(index).unwrap_or(index + 1)
            }
            _ => index + 1,
        }
    }

    fn follows_type(&self, index: usize) -> bool {
        index > 0 && self.word(index - 1).is_some_and(is_capitalized)
    }

    /// The index after the type arguments, or the type parameters, the `<` at
    /// `index` opens. `None` for a comparison.
    pub(crate) fn after_type_arguments(&self, index: usize) -> Option<usize> {
        let mut depth = 0usize;
        for (at, token) in (index..)
            .zip(self.tokens.get(index..)?)
            .take(MAX_TYPE_ARGUMENTS)
        {
            match (token.kind, token.text) {
                (Kind::Symbol, "<") => depth += 1,
                (Kind::Symbol, ">") if depth <= 1 => return Some(at + 1),
                (Kind::Symbol, ">") => depth -= 1,
                (Kind::Word, _) | (Kind::Symbol, "." | "," | "?" | "&" | "[" | "]" | "@") => {}
                _ => return None,
            }
        }
        None
    }

    /// Whether the token at `index` is the first of a statement. One goes on
    /// after a line that ends with a `=`, a comma, a dot or `by`, and on one
    /// that starts with a dot.
    pub(crate) fn starts_statement(&self, index: usize) -> bool {
        let (Some(before), Some(token)) = (self.before(index), self.get(index)) else {
            return true;
        };
        let goes_on = matches!(before.text, "=" | "," | "." | "?." | "by")
            || matches!(token.text, "." | "?.");
        !goes_on && (token.starts_line || matches!(before.text, ";" | "{" | "}" | "->"))
    }

    /// The word naming the block that the brace at `open` opens: `if` for
    /// `if (…) {`, `allprojects` for `configure(allprojects) {`.
    pub(crate) fn block_name(&self, open: usize) -> Option<&'s str> {
        let before = open.checked_sub(1)?;
        if !self.is(before, ")") {
            return self.word(before);
        }
        let arguments = self.opening(before)?;
        let name = self.word(arguments.checked_sub(1)?)?;
        if name == "configure" {
            self.word(arguments + 1)
        } else {
            Some(name)
        }
    }

    /// The bytes of the source `tokens` span.
    pub(super) fn bytes(&self, tokens: &Range<usize>) -> Range<usize> {
        let start = self.get(tokens.start).map_or(usize::MAX, |token| token.at);
        let last = tokens.end.min(self.tokens.len()).checked_sub(1);
        let end = last.map_or(0, |last| self.tokens[last].end());
        start..end.max(start)
    }

    /// The parts of what the bracket at `open` opens that commas separate,
    /// none when it holds nothing.
    pub(crate) fn parts(&self, open: usize) -> Vec<Range<usize>> {
        self.separated(open + 1..self.closing(open))
    }

    /// The parts of `tokens` that commas separate, none when it is empty.
    pub(crate) fn separated(&self, tokens: Range<usize>) -> Vec<Range<usize>> {
        let close = tokens.end.min(self.tokens.len());
        let mut parts = Vec::new();
        let mut start = tokens.start;
        let mut index = start;
        while index < close {
            if self.is(index, ",") {
                parts.push(start..index);
                start = index + 1;
            }
            index = self.after(index);
        }
        if start < close {
            parts.push(start..close);
        }
        parts
    }

    /// The first string a statement sets `name` to (`group = 'org.qa'`,
    /// `group 'org.qa'`), in no block or in those `enters` accepts the name of
    /// ([`Self::block_name`]): the others set it for something else. With
    /// `within`, only what a block of that name holds is read.
    pub(crate) fn string_set(
        &self,
        name: &str,
        within: Option<&str>,
        enters: impl Fn(&str) -> bool,
    ) -> Option<String> {
        let mut index = 0;
        // Where the last block called `within` ends.
        let mut end = 0;
        while let Some(token) = self.get(index) {
            let is_read = within.is_none() || index < end;
            if is_read && self.word(index) == Some(name) && self.starts_statement(index) {
                let value = self.get(index + 1 + usize::from(self.is(index + 1, "=")));
                let value = value.and_then(Token::literal);
                if value.is_some() {
                    return value;
                }
            }
            let block = token.is("{").then(|| self.block_name(index)).flatten();
            let is_entered = block.is_some_and(&enters);
            if is_entered && block == within {
                end = end.max(self.closing(index));
            }
            index = if is_entered {
                index + 1
            } else {
                self.after(index)
            };
        }
        None
    }
}

/// The bracket each one goes with. One a file leaves open ends with what is
/// around it, and one that closes nothing goes with none.
fn pairs(tokens: &[Token<'_>]) -> Vec<Option<usize>> {
    let mut pairs = vec![None; tokens.len()];
    let mut open: Vec<usize> = Vec::new();
    let mut braces = 0usize;
    for (index, token) in tokens.iter().enumerate() {
        if token.is_opening() {
            braces += usize::from(token.is("{"));
            open.push(index);
            continue;
        }
        let opening = match token.text {
            _ if token.kind != Kind::Symbol => continue,
            ")" => "(",
            "]" => "[",
            "}" if braces > 0 => "{",
            _ => continue,
        };
        // A brace closes the parentheses left open in it, not the reverse.
        let found = if opening == "{" {
            open.iter().rposition(|&other| tokens[other].is("{"))
        } else {
            let looked = open.len().saturating_sub(MAX_UNCLOSED)..open.len();
            looked
                .rev()
                .take_while(|&other| !tokens[open[other]].is("{"))
                .find(|&other| tokens[open[other]].is(opening))
        };
        let Some(found) = found else {
            continue;
        };
        for unclosed in open.drain(found + 1..) {
            pairs[unclosed] = Some(index);
        }
        if let Some(opened) = open.pop() {
            braces -= usize::from(tokens[opened].is("{"));
            pairs[opened] = Some(index);
            pairs[index] = Some(opened);
        }
    }
    pairs
}

/// The code of `source`, that of the file first, then what each of its
/// strings interpolates.
pub(super) fn read(source: &str) -> Vec<Code<'_>> {
    let mut reader = Reader::of(source, Language::Groovy);
    let file = reader.code(false).unwrap_or_default();
    std::iter::once(file)
        .chain(reader.interpolated)
        .map(Code::of)
        .collect()
}

/// `source` with spaces in the place of its comments: the same lines, and what
/// they hold at the same bytes.
pub(crate) fn without_comments(source: &str, language: Language) -> String {
    let mut reader = Reader::of(source, language);
    reader.code(false);
    let mut code = String::with_capacity(source.len());
    for comment in reader.comments {
        code.push_str(&source[code.len()..comment.start]);
        let blank = |byte| if byte == b'\n' { '\n' } else { ' ' };
        code.extend(source[comment].bytes().map(blank));
    }
    code.push_str(&source[code.len()..]);
    code
}

/// How a kind of string is written.
struct Quotes {
    opening: &'static str,
    closing: &'static str,
    spans_lines: bool,
    interpolates: bool,
}

const QUOTES: [Quotes; 6] = [
    Quotes {
        opening: "\"\"\"",
        closing: "\"\"\"",
        spans_lines: true,
        interpolates: true,
    },
    Quotes {
        opening: "'''",
        closing: "'''",
        spans_lines: true,
        interpolates: false,
    },
    Quotes {
        opening: "\"",
        closing: "\"",
        spans_lines: false,
        interpolates: true,
    },
    Quotes {
        opening: "'",
        closing: "'",
        spans_lines: false,
        interpolates: false,
    },
    Quotes {
        opening: "$/",
        closing: "/$",
        spans_lines: true,
        interpolates: true,
    },
    Quotes {
        opening: "/",
        closing: "/",
        spans_lines: false,
        interpolates: true,
    },
];

struct Reader<'s> {
    source: &'s str,
    language: Language,
    at: usize,
    line: usize,
    /// Whether nothing was read of the line yet.
    starts_line: bool,
    /// The bytes of each comment of the file, those of what its strings
    /// interpolate aside.
    comments: Vec<Range<usize>>,
    interpolated: Vec<Vec<Token<'s>>>,
    depth: usize,
    /// Whether the interpolations are taken for text, one of them having no
    /// end.
    is_plain: bool,
    /// For each of [`QUOTES`], the end of the line one was found alone on: so
    /// are those after it.
    lone_until: [usize; QUOTES.len()],
    /// Where the last `/$` of the source is.
    last_dollar_end: usize,
}

impl<'s> Reader<'s> {
    fn of(source: &'s str, language: Language) -> Self {
        Self {
            source,
            language,
            at: 0,
            line: 1,
            starts_line: true,
            comments: Vec::new(),
            interpolated: Vec::new(),
            depth: 0,
            is_plain: false,
            lone_until: [0; QUOTES.len()],
            last_dollar_end: source.rfind("/$").unwrap_or(0),
        }
    }

    fn rest(&self) -> &'s str {
        &self.source[self.at..]
    }

    /// Goes over `length` bytes of comment or of string.
    fn skip(&mut self, length: usize) {
        let skipped = &self.rest()[..length];
        self.line += skipped.matches('\n').count();
        self.at += length;
    }

    /// Goes over a comment of `length` bytes.
    fn comment(&mut self, length: usize) {
        if self.depth == 0 {
            self.comments.push(self.at..self.at + length);
        }
        self.skip(length);
    }

    /// The tokens up to the end of the source, or up to the `}` ending an
    /// interpolation: `None` when nothing ends it.
    fn code(&mut self, is_interpolated: bool) -> Option<Vec<Token<'s>>> {
        let mut tokens: Vec<Token<'s>> = Vec::new();
        let mut braces = 0usize;
        loop {
            let rest = self.rest();
            let Some(next) = rest.chars().next() else {
                return (!is_interpolated).then_some(tokens);
            };
            if next == '\n' {
                self.skip(1);
                self.starts_line = true;
                continue;
            }
            if next.is_whitespace() {
                self.at += next.len_utf8();
                continue;
            }
            // A statement going on after the end of its line.
            if let Some(length) = ["\\\n", "\\\r\n"]
                .iter()
                .find_map(|end| rest.starts_with(end).then_some(end.len()))
            {
                self.skip(length);
                continue;
            }
            if self.at == 0 && rest.starts_with("#!") {
                self.comment(rest.find('\n').unwrap_or(rest.len()));
                continue;
            }
            if let Some(length) = comment_length(rest, self.language == Language::Kotlin) {
                self.comment(length);
                continue;
            }

            let (at, line) = (self.at, self.line);
            let starts_line = std::mem::take(&mut self.starts_line);
            let kind = if self.string(tokens.last(), starts_line) {
                Kind::Text
            } else if let Some(length) = name_length(rest) {
                self.at += length;
                Kind::Word
            } else if next.is_ascii_digit() {
                self.at += number_length(rest);
                Kind::Number
            } else {
                match next {
                    '{' => braces += 1,
                    '}' if is_interpolated && braces == 0 => {
                        self.at += 1;
                        return Some(tokens);
                    }
                    '}' => braces = braces.saturating_sub(1),
                    _ => {}
                }
                let symbol = SYMBOLS.iter().find(|symbol| rest.starts_with(**symbol));
                self.at += symbol.map_or(next.len_utf8(), |symbol| symbol.len());
                Kind::Symbol
            };
            tokens.push(Token {
                kind,
                text: &self.source[at..self.at],
                at,
                line,
                starts_line,
            });
        }
    }

    /// Reads the string the rest starts with, if it does. A lone quote is one
    /// of a text taken for code.
    fn string(&mut self, previous: Option<&Token<'s>>, starts_line: bool) -> bool {
        let rest = self.rest();
        let kind = QUOTES
            .iter()
            .position(|quotes| self.has(quotes) && rest.starts_with(quotes.opening))
            .filter(|&kind| match QUOTES[kind].opening {
                "/" => self.starts_pattern(previous, starts_line),
                "$/" => self.at + 2 <= self.last_dollar_end,
                _ => true,
            })
            .filter(|&kind| self.at >= self.lone_until[kind]);
        kind.is_some_and(|kind| self.quoted(kind))
    }

    /// Whether the language writes strings, or characters, between `quotes`.
    fn has(&self, quotes: &Quotes) -> bool {
        self.language == Language::Groovy || matches!(quotes.opening, "\"\"\"" | "\"" | "'")
    }

    /// Whether a backslash between `quotes` escapes what follows it.
    fn escapes(&self, quotes: &Quotes) -> bool {
        match self.language {
            Language::Groovy => quotes.opening != "$/",
            Language::Kotlin => !quotes.spans_lines,
        }
    }

    /// Whether a `/` after `previous` starts a pattern (`x =~ /\{.*/`) rather
    /// than dividing: Groovy reads a division after a value only.
    fn starts_pattern(&self, previous: Option<&Token<'s>>, starts_line: bool) -> bool {
        let Some(previous) = previous.filter(|_| !starts_line) else {
            return true;
        };
        match previous.kind {
            Kind::Number | Kind::Text => false,
            Kind::Symbol => !matches!(previous.text, ")" | "]" | "}" | "++" | "--"),
            Kind::Word => {
                // `split /, /`: the argument of a call without parentheses.
                let is_apart = previous.end() < self.at;
                let is_beside = |c: char| !c.is_whitespace() && c != '=';
                matches!(previous.text, "return" | "case" | "in" | "assert" | "else")
                    || is_apart && self.rest()[1..].starts_with(is_beside)
            }
        }
    }

    /// Reads a string written between the quotes `kind`, and what it
    /// interpolates.
    fn quoted(&mut self, kind: usize) -> bool {
        let quotes = &QUOTES[kind];
        let (start, line, known) = (self.at, self.line, self.interpolated.len());
        let lone_until = self.lone_until;
        self.at += quotes.opening.len();
        loop {
            let rest = self.rest();
            if rest.starts_with(quotes.closing) {
                self.at += match self.language {
                    // The last three end it: `"""say "yes""""`.
                    Language::Kotlin if quotes.spans_lines => {
                        rest.len() - rest.trim_start_matches('"').len()
                    }
                    _ => quotes.closing.len(),
                };
                return true;
            }
            let Some(next) = rest.chars().next() else {
                break;
            };
            let is_interpolation = quotes.interpolates
                && !self.is_plain
                && self.depth < MAX_INTERPOLATION_DEPTH
                && rest.starts_with("${");
            if is_interpolation {
                self.at += 2;
                if !self.interpolation() {
                    // The file ends in it: no other one is worth reading.
                    self.is_plain = true;
                    self.lone_until = lone_until;
                    (self.at, self.line) = (start, line);
                    self.interpolated.truncate(known);
                    return self.quoted(kind);
                }
                continue;
            }
            match next {
                '\n' if !quotes.spans_lines => break,
                '\\' if self.escapes(quotes) => {
                    // A pattern escapes its slashes alone: `/a\\\/b/`.
                    let is_pattern = quotes.opening == "/";
                    let escaped = rest[1..].chars().next();
                    let escaped = escaped.filter(|escaped| !is_pattern || *escaped == '/');
                    self.skip(1 + escaped.map_or(0, char::len_utf8));
                }
                _ => self.skip(next.len_utf8()),
            }
        }
        // A text block nothing closes reaches the end of the file.
        if quotes.spans_lines && self.rest().is_empty() {
            return true;
        }
        self.lone_until[kind] = self.at;
        (self.at, self.line) = (start, line);
        self.interpolated.truncate(known);
        false
    }

    fn interpolation(&mut self) -> bool {
        self.depth += 1;
        self.starts_line = true;
        let tokens = self.code(true);
        self.starts_line = false;
        self.depth -= 1;
        let is_read = tokens.is_some();
        self.interpolated.extend(tokens.filter(|t| !t.is_empty()));
        is_read
    }
}

fn is_word_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

/// The length of the name or the keyword `text` starts with, if it does. Kotlin
/// writes any name between backticks: `java-library`.
fn name_length(text: &str) -> Option<usize> {
    if let Some(quoted) = text.strip_prefix('`') {
        let end = quoted.find(['`', '\n'])?;
        return quoted[end..].starts_with('`').then_some(end + 2);
    }
    text.starts_with(is_word_start).then(|| word_length(text))
}

fn word_length(text: &str) -> usize {
    text.find(|c: char| !is_word_start(c) && !c.is_numeric())
        .unwrap_or(text.len())
}

/// `10L`, `0x1F`, `2.5f`, but the `5` of `5.times { }` and of `5..9`.
fn number_length(text: &str) -> usize {
    let whole = word_length(text);
    let fraction = text[whole..]
        .strip_prefix('.')
        .filter(|fraction| fraction.starts_with(|c: char| c.is_ascii_digit()));
    whole + fraction.map_or(0, |fraction| 1 + word_length(fraction))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tokens of the file, then those of each interpolation.
    fn texts(source: &str) -> Vec<Vec<&str>> {
        read(source)
            .iter()
            .map(|code| code.tokens.iter().map(|token| token.text).collect())
            .collect()
    }

    fn assert_code(cases: &[(&str, &[&str])]) {
        for (source, expected) in cases {
            assert_eq!(texts(source)[0], *expected, "{source:?}");
        }
    }

    #[test]
    fn comments_are_no_code() {
        assert_code(&[
            ("a // b {", &["a"]),
            ("/* a { */ b", &["b"]),
            ("a /* b\n * } */ c", &["a", "c"]),
            ("/** a */", &[]),
            ("a /* b", &["a"]),
            ("#!/usr/bin/env groovy\na", &["a"]),
            ("x = \"// {\" }", &["x", "=", "\"// {\"", "}"]),
            (r#"x = "a\"{" // }"#, &["x", "=", r#""a\"{""#]),
        ]);
    }

    /// Issue #263: neither the lines nor what a string holds change.
    #[test]
    fn comments_are_blanked_in_place() {
        for (source, expected) in [
            ("a // b\nc", "a     \nc"),
            ("/* é\n*/ a", "     \n   a"),
            ("a /* b */ c /* d", "a         c     "),
            ("x '**/*.java' // y", "x '**/*.java'     "),
            ("u \"http://a/*\" /**/ v", "u \"http://a/*\"      v"),
            (r"x = /a\/*b/ /* c */", r"x = /a\/*b/        "),
            ("'''\n// a\n''' // b", "'''\n// a\n'''     "),
            ("\"${a /* b */}\" /* c */", "\"${a /* b */}\"        "),
            ("a\r\n// b\r\nc", "a\r\n     \nc"),
            ("", ""),
        ] {
            let code = without_comments(source, Language::Groovy);
            assert_eq!(code, expected, "{source:?}");
        }
    }

    #[test]
    fn strings_are_one_token() {
        assert_code(&[
            ("x = '{' + \"{\"", &["x", "=", "'{'", "+", "\"{\""]),
            ("x = 'don\"t {'", &["x", "=", "'don\"t {'"]),
            // A lone quote is not one: the braces after it count.
            ("x = 'open {", &["x", "=", "'", "open", "{"]),
            ("x = '''{\n}''' }", &["x", "=", "'''{\n}'''", "}"]),
            ("x = '''a\nb", &["x", "=", "'''a\nb"]),
            ("$/a / b/$ c", &["$/a / b/$", "c"]),
        ]);
    }

    /// Patterns, told from a division by what precedes them.
    #[test]
    fn patterns_are_strings() {
        assert_code(&[
            (r"x =~ /\{ \/* '/ }", &["x", "=~", r"/\{ \/* '/", "}"]),
            ("f(/[{]/, a)", &["f", "(", "/[{]/", ",", "a", ")"]),
            ("return /{/", &["return", "/{/"]),
            ("a / b { c / d }", &["a", "/", "b", "{", "c", "/", "d", "}"]),
            ("ab[0] / 2 // {", &["ab", "[", "0", "]", "/", "2"]),
            ("{ i++ / 2 } // x/", &["{", "i", "++", "/", "2", "}"]),
            ("{ x -> /it's {/ }", &["{", "x", "->", "/it's {/", "}"]),
            ("a << /{'/ }", &["a", "<<", "/{'/", "}"]),
            ("line.split /, /", &["line", ".", "split", "/, /"]),
            ("n /= 2 // a/", &["n", "/=", "2"]),
            (r"~/a:\\/\\/.+/ b", &["~", r"/a:\\/\\/.+/", "b"]),
        ]);
    }

    /// Issue #309: comments of Kotlin nest, and its raw strings escape nothing
    /// and may end with a quote. It has no patterns, and any name between
    /// backticks.
    #[test]
    fn kotlin_is_read_by_its_own_rules() {
        for (source, expected) in [
            ("a /* b /* c */ d */ e", &["a", "e"][..]),
            ("a /* b /* c */ d", &["a"]),
            (r#"x = """{\""" }"#, &["x", "=", r#""""{\""""#, "}"]),
            (
                r#"x = """say "{"""" }"#,
                &["x", "=", r#""""say "{"""""#, "}"],
            ),
            (r#"x = """""" }"#, &["x", "=", r#""""""""#, "}"]),
            (
                r#"x = "\"{" + '"' }"#,
                &["x", "=", r#""\"{""#, "+", "'\"'", "}"],
            ),
            (
                "a = b / c { d / e }",
                &["a", "=", "b", "/", "c", "{", "d", "/", "e", "}"],
            ),
            ("x\n/ y { // z/", &["x", "/", "y", "{"]),
            ("`java-library` { `a", &["`java-library`", "{", "`", "a"]),
        ] {
            let code = Code::of_file(source, Language::Kotlin);
            let texts: Vec<&str> = code.tokens.iter().map(|token| token.text).collect();
            assert_eq!(texts, expected, "{source:?}");
        }
    }

    #[test]
    fn a_statement_may_span_lines() {
        let code = &read("a = b\n.c(1,\n2)\nd = \ne; f { g } h\n?.i\nj by\nk { l -> m }.n")[0];
        let starting = (0..code.tokens.len()).filter(|&index| code.starts_statement(index));
        let words: Vec<&str> = starting.filter_map(|index| code.word(index)).collect();
        assert_eq!(words, ["a", "d", "f", "g", "h", "j", "l", "m"]);
    }

    #[test]
    fn numbers_and_symbols_are_told_apart() {
        assert_code(&[
            ("5.times { }", &["5", ".", "times", "{", "}"]),
            ("(1..5)", &["(", "1", "..", "5", ")"]),
            ("2.5f + 0x1F", &["2.5f", "+", "0x1F"]),
            ("a?.b*.c", &["a", "?.", "b", "*.", "c"]),
            (
                "Map<A, List<B>> x",
                &["Map", "<", "A", ",", "List", "<", "B", ">", ">", "x"],
            ),
            ("this.&run", &["this", ".&", "run"]),
        ]);
    }

    #[test]
    fn interpolations_are_code() {
        assert_eq!(
            texts(r#"a = "x ${f("}", b)} y ${c}" + 'd ${e}'"#),
            [
                vec!["a", "=", r#""x ${f("}", b)} y ${c}""#, "+", "'d ${e}'"],
                vec!["f", "(", "\"}\"", ",", "b", ")"],
                vec!["c"],
            ]
        );
        assert_eq!(
            texts("\"\"\"\n${ a.each { \"${it}\" } }\n\"\"\"")[1..],
            [vec!["it"], vec!["a", ".", "each", "{", "\"${it}\"", "}"]]
        );
    }

    /// One that is never closed is text, whatever follows it.
    #[test]
    fn an_endless_interpolation_is_text() {
        let quoted = "\"${\" + \"${\" b\n".repeat(2000);
        let code = read(&quoted);
        assert_eq!(code.len(), 1);
        assert_eq!(code[0].tokens[0].text, "\"${\"");
        assert_eq!(code[0].tokens.len(), 8000);
    }

    /// A long line of quotes nothing closes is read in one go.
    #[test]
    fn lone_quotes_and_brackets_are_read_once() {
        for repeated in ["\\\"", "$/ ", "}(", ")(", "\"${", "/${\"${"] {
            let source = repeated.repeat(50_000);
            assert!(!read(&source)[0].tokens.is_empty(), "{repeated}");
        }
    }

    #[test]
    fn lines_are_those_of_the_source() {
        let source = "a\n/*\n*/ '''\n''' b \\\n c\nd";
        let code = read(source);
        let lines: Vec<(&str, usize, bool)> = code[0]
            .tokens
            .iter()
            .map(|token| (token.text, token.line, token.starts_line))
            .collect();
        assert_eq!(
            lines,
            [
                ("a", 1, true),
                ("'''\n'''", 3, true),
                ("b", 4, false),
                ("c", 5, false),
                ("d", 6, true),
            ]
        );
        assert_eq!(code[0].tokens[1].end_line(), 4);
    }

    #[test]
    fn brackets_go_in_pairs() {
        let pairs_of = |source: &str| read(source)[0].pairs.clone();
        assert_eq!(pairs_of("( [ ] )"), [Some(3), Some(2), Some(1), Some(0)]);
        // The brace ends what is left open in it.
        assert_eq!(pairs_of("{ ( }"), [Some(2), Some(2), Some(0)]);
        // Neither of these closes the brace.
        assert_eq!(pairs_of("( { ) }"), [None, Some(3), None, Some(1)]);
        assert_eq!(pairs_of("} ("), [None, None]);
        let code = &read("f(a, [b, c], { d, e })")[0];
        let parts: Vec<usize> = code.parts(1).iter().map(Range::len).collect();
        assert_eq!(parts, [1, 5, 5]);
        let code = &read("f(Map<String, List<A>> a, b < c, d > e)")[0];
        let parts: Vec<usize> = code.parts(1).iter().map(Range::len).collect();
        assert_eq!(parts, [10, 3, 3]);
        assert_eq!(read("f()")[0].parts(1).len(), 0);
    }
}
