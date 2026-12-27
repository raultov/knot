//! A C or C++ text as its preprocessor reads it: the tokens of its code, and
//! its directives.

use std::ops::Range;

/// The words of the languages that are types.
pub(super) const TYPE_WORDS: [&str; 15] = [
    "auto", "bool", "char", "char16_t", "char32_t", "char8_t", "double", "float", "int", "long",
    "short", "signed", "unsigned", "void", "wchar_t",
];

/// What a string starts with besides its quotes: `L"…"`, `u8R"(…)"`.
const STRING_PREFIXES: [&[u8]; 9] = [b"L", b"LR", b"R", b"U", b"UR", b"u", b"u8", b"u8R", b"uR"];

/// How many tokens a group or the arguments of a template are read for, at
/// most: the brackets of a broken text go on to its end.
const MAX_GROUP: usize = 512;

/// A piece of code; comments and white space are none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Token {
    /// A keyword or a name.
    Word,
    /// A string, a character or a number.
    Literal,
    /// `::`.
    Scope,
    /// Any other character.
    Symbol(u8),
}

/// The macros defined for the files of assembler alone.
const FOR_ASSEMBLER: [&str; 2] = ["__ASSEMBLER__", "__ASSEMBLY__"];

/// Whether the branch the conditional `line` opens is for assembler alone, and
/// whether its `#else` is: `#ifdef __ASSEMBLER__`, `#ifndef __ASSEMBLY__`.
fn asks_for_assembler(line: &str) -> (bool, bool) {
    let code = Code::of(line.trim_start_matches('#'));
    let words: Vec<&str> = (0..code.tokens.len()).map(|at| code.text(at)).collect();
    match words[..] {
        ["ifdef", name] | ["if", "defined", "(", name, ")"] | ["if", "defined", name] => {
            (FOR_ASSEMBLER.contains(&name), false)
        }
        ["ifndef", name]
        | ["if", "!", "defined", "(", name, ")"]
        | ["if", "!", "defined", name] => (false, FOR_ASSEMBLER.contains(&name)),
        _ => (false, false),
    }
}

/// What a line starting with `#` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Directive {
    /// `#if`, `#ifdef`, `#ifndef`.
    If,
    /// `#else`, `#elif`.
    Else,
    EndIf,
    Other,
}

/// The tokens of a text and its directives, with their bytes.
pub(super) struct Code<'s> {
    pub source: &'s str,
    /// Whether it is C++, of which `<` may open the arguments of a template.
    pub is_cpp: bool,
    pub tokens: Vec<(Token, Range<usize>)>,
    /// Each with the number of tokens before it.
    pub directives: Vec<(Directive, Range<usize>, usize)>,
}

impl<'s> Code<'s> {
    pub(super) fn of(source: &'s str) -> Self {
        let mut reader = Reader::of(source);
        let (mut tokens, mut directives) = (Vec::new(), Vec::new());
        while let Some((read, bytes)) = reader.read() {
            match read {
                Read::Token(token) => tokens.push((token, bytes)),
                Read::Directive => {
                    let directive = directive_of(&source[bytes.clone()]);
                    directives.push((directive, bytes, tokens.len()));
                }
            }
        }
        Self {
            source,
            is_cpp: true,
            tokens,
            directives,
        }
    }

    /// The same without the assembler of a header that assembler files include
    /// too, its directives aside, and the bytes of its tokens: what
    /// `#ifdef __ASSEMBLER__` holds, and what is from `.macro` to `.endm`.
    pub(super) fn without_assembler(mut self) -> (Self, Vec<Range<usize>>) {
        let mut parts = self.for_assembler();
        parts.extend(self.macros_of_assembler());
        if parts.is_empty() {
            return (self, Vec::new());
        }
        let is_assembler = |at: usize| parts.iter().any(|part| part.contains(&at));
        let is_left_out: Vec<bool> = (0..self.tokens.len()).map(is_assembler).collect();
        let mut kept_before = Vec::with_capacity(is_left_out.len() + 1);
        let mut kept = 0;
        for left_out in &is_left_out {
            kept_before.push(kept);
            kept += usize::from(!left_out);
        }
        kept_before.push(kept);
        for (_, _, before) in &mut self.directives {
            *before = kept_before[*before];
        }
        let tokens = std::mem::take(&mut self.tokens).into_iter();
        let (left_out, tokens): (Vec<_>, Vec<_>) =
            tokens.zip(is_left_out).partition(|(_, left_out)| *left_out);
        self.tokens = tokens.into_iter().map(|(token, _)| token).collect();
        let bytes = left_out.into_iter().map(|((_, bytes), _)| bytes);
        (self, bytes.collect())
    }

    /// The tokens of the branches of conditionals that are read for a file of
    /// assembler alone.
    fn for_assembler(&self) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        // For each conditional open, whether a branch may be for assembler:
        // the one read, and the next.
        let mut open: Vec<(Option<usize>, bool)> = Vec::new();
        for (directive, bytes, before) in &self.directives {
            let end_of_branch = |start: Option<usize>| start.map(|start| start..*before);
            match directive {
                Directive::If => {
                    let (this, next) = asks_for_assembler(&self.source[bytes.clone()]);
                    open.push((this.then_some(*before), next));
                }
                Directive::Else => {
                    if let Some((branch, next)) = open.last_mut() {
                        found.extend(end_of_branch(branch.take()));
                        let is_last = word_of(&self.source[bytes.clone()]) == "else";
                        *branch = (*next && is_last).then_some(*before);
                    }
                }
                Directive::EndIf => {
                    found.extend(open.pop().and_then(|(branch, _)| end_of_branch(branch)));
                }
                Directive::Other => {}
            }
        }
        found
    }

    /// The tokens from each `.macro` starting a line to its `.endm`.
    fn macros_of_assembler(&self) -> Vec<Range<usize>> {
        let is = |at: usize, word: &str| self.is_symbol(at, b'.') && self.text(at + 1) == word;
        let starts = |at: &usize| is(*at, "macro") && (*at == 0 || self.starts_line(*at));
        let mut found: Vec<Range<usize>> = Vec::new();
        for start in (0..self.tokens.len()).filter(starts) {
            if found.last().is_some_and(|last| last.contains(&start)) {
                continue;
            }
            if let Some(end) = (start..self.tokens.len()).find(|at| is(*at, "endm")) {
                found.push(start..end + 2);
            }
        }
        found
    }

    /// The token `at`, if there is one.
    pub(super) fn token(&self, at: usize) -> Option<Token> {
        self.tokens.get(at).map(|(token, _)| *token)
    }

    /// The bytes of the token `at`, which is one of the text.
    pub(super) fn bytes(&self, at: usize) -> &Range<usize> {
        &self.tokens[at].1
    }

    /// The text of the token `at`, empty after the last one.
    pub(super) fn text(&self, at: usize) -> &'s str {
        self.tokens
            .get(at)
            .map_or("", |(_, bytes)| &self.source[bytes.clone()])
    }

    pub(super) fn is_symbol(&self, at: usize, byte: u8) -> bool {
        self.token(at) == Some(Token::Symbol(byte))
    }

    /// Whether the token `at`, which is not the first one, is on another line
    /// than the one before.
    pub(super) fn starts_line(&self, at: usize) -> bool {
        let between = self.bytes(at - 1).end..self.bytes(at).start;
        self.source[between].contains('\n')
    }

    /// Whether a directive is between the token `at` and the one before.
    pub(super) fn has_directive_before(&self, at: usize) -> bool {
        let found = self
            .directives
            .binary_search_by_key(&at, |(_, _, before)| *before);
        found.is_ok()
    }

    /// The token `at`, or the one after the conditional whose first branch
    /// ends before it.
    pub(super) fn after_other_branches(&self, at: usize) -> usize {
        let first = self
            .directives
            .partition_point(|(_, _, before)| *before < at);
        let mut directives = self.directives[first..].iter();
        let is_other = directives
            .next()
            .is_some_and(|(directive, _, before)| *before == at && *directive == Directive::Else);
        if !is_other {
            return at;
        }
        let mut depth = 1_usize;
        for (directive, _, before) in directives {
            match directive {
                Directive::If => depth += 1,
                Directive::EndIf => depth -= 1,
                Directive::Else | Directive::Other => {}
            }
            if depth == 0 {
                return *before;
            }
        }
        at
    }

    /// The tokens a group starting at token `at` may be of, with their places.
    fn group_from(&self, at: usize) -> impl Iterator<Item = (usize, Token)> {
        let tokens = self.tokens.iter().enumerate().skip(at).take(MAX_GROUP);
        tokens.map(|(at, (token, _))| (at, *token))
    }

    /// The token after the brackets opened at token `at`, or `at` itself for
    /// those not closed.
    pub(super) fn after_group(&self, at: usize) -> usize {
        let mut depth = 0_usize;
        for (end, token) in self.group_from(at) {
            match token {
                Token::Symbol(b'(' | b'[' | b'{') => depth += 1,
                Token::Symbol(b')' | b']' | b'}') => depth = depth.saturating_sub(1),
                _ => {}
            }
            if depth == 0 {
                return end + usize::from(end > at);
            }
        }
        at
    }

    /// The token after the arguments at token `at`, or `at` itself for none.
    pub(super) fn after_arguments(&self, at: usize) -> usize {
        if self.is_symbol(at, b'(') {
            self.after_group(at)
        } else {
            at
        }
    }

    /// The token after the template arguments opened at token `at`: none when
    /// it is no `<`, or the operator, which has a space on each side.
    pub(super) fn after_template(&self, at: usize) -> Option<usize> {
        let is_apart = |at: usize| {
            let next = self.tokens.get(at + 1);
            next.is_none_or(|(_, bytes)| bytes.start > self.bytes(at).end)
        };
        if !self.is_cpp || !self.is_symbol(at, b'<') {
            return None;
        }
        let is_operator = at.checked_sub(1).is_some_and(is_apart) && is_apart(at);
        if is_operator && self.text(at - 1) != "template" {
            return None;
        }
        let (mut angles, mut brackets) = (0_usize, 0_usize);
        for (end, token) in self.group_from(at) {
            match token {
                Token::Symbol(b'(' | b'[' | b'{') => brackets += 1,
                Token::Symbol(b')' | b']' | b'}') => brackets = brackets.checked_sub(1)?,
                _ if brackets > 0 => {}
                Token::Symbol(b';') => return None,
                Token::Symbol(b'<') => angles += 1,
                Token::Symbol(b'>') if !self.is_symbol(end - 1, b'-') => {
                    angles -= 1;
                    if angles == 0 {
                        return Some(end + 1);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// The token after the scopes and the template arguments a name goes on
    /// with at token `at`: `::Inner`, `<T *>`.
    pub(super) fn after_path(&self, at: usize) -> usize {
        let mut at = at;
        loop {
            match self.token(at) {
                Some(Token::Scope) => {
                    at += 1 + usize::from(self.token(at + 1) == Some(Token::Word))
                }
                Some(Token::Symbol(b'<')) => match self.after_template(at) {
                    Some(after) => at = after,
                    None => return at,
                },
                _ => return at,
            }
        }
    }
}

/// The first word of the directive `line`.
pub(super) fn word_of(line: &str) -> &str {
    let line = line.trim_start_matches('#').trim_start();
    let end = line.find(|c: char| !c.is_alphanumeric() && c != '_');
    &line[..end.unwrap_or(line.len())]
}

/// The comments in the directive `line` that something of it follows, and the
/// starts of comments in its strings.
pub(super) fn comments_in(line: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut reader = Reader::of(line);
    while reader.at < line.len() {
        let start = reader.at;
        match (reader.byte(0), reader.byte(1)) {
            (b'/', b'/') => break,
            (b'/', b'*') => {
                reader.at += 2;
                reader.skip_to(b"*/");
                let rest = line[reader.at..].replace('\\', "");
                if !rest.trim().is_empty() {
                    found.push(start..reader.at);
                }
            }
            (quote @ (b'"' | b'\''), _) => {
                reader.skip_quoted(quote);
                let text = &line[start..reader.at.min(line.len())];
                found.extend(
                    text.match_indices("/*")
                        .map(|(at, _)| start + at..start + at + 1),
                );
            }
            _ => reader.at += 1,
        }
    }
    found
}

/// What the directive `line` is, by its first word.
fn directive_of(line: &str) -> Directive {
    match word_of(line) {
        "if" | "ifdef" | "ifndef" => Directive::If,
        "else" | "elif" | "elifdef" | "elifndef" => Directive::Else,
        "endif" => Directive::EndIf,
        _ => Directive::Other,
    }
}

enum Read {
    Token(Token),
    Directive,
}

struct Reader<'s> {
    bytes: &'s [u8],
    at: usize,
    /// Whether nothing precedes `at` on its line.
    is_line_start: bool,
}

pub(super) fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' || byte >= 0x80
}

impl<'s> Reader<'s> {
    fn of(source: &'s str) -> Self {
        Self {
            bytes: source.as_bytes(),
            at: 0,
            is_line_start: true,
        }
    }

    fn byte(&self, ahead: usize) -> u8 {
        self.bytes.get(self.at + ahead).copied().unwrap_or(0)
    }

    /// Goes past `end`, or to the end of the text when it is not found.
    fn skip_to(&mut self, end: &[u8]) {
        let rest = &self.bytes[self.at..];
        let found = rest.windows(end.len()).position(|window| window == end);
        self.at = found.map_or(self.bytes.len(), |found| self.at + found + end.len());
    }

    /// Goes past the line break `\` hides, if there is one at `at`.
    fn skip_hidden_break(&mut self) -> bool {
        let length = match (self.byte(0), self.byte(1), self.byte(2)) {
            (b'\\', b'\n', _) => 2,
            (b'\\', b'\r', b'\n') => 3,
            _ => return false,
        };
        self.at += length;
        true
    }

    /// Goes to the end of a `//` comment.
    fn skip_line_comment(&mut self) {
        while self.at < self.bytes.len() && self.byte(0) != b'\n' {
            if !self.skip_hidden_break() {
                self.at += 1;
            }
        }
    }

    /// Goes to the end of a directive.
    fn skip_directive(&mut self) {
        while self.at < self.bytes.len() && self.byte(0) != b'\n' {
            match (self.byte(0), self.byte(1)) {
                (b'/', b'/') => return self.skip_line_comment(),
                (b'/', b'*') => {
                    self.at += 2;
                    self.skip_to(b"*/");
                }
                (quote @ (b'"' | b'\''), _) => self.skip_quoted(quote),
                _ => {
                    if !self.skip_hidden_break() {
                        self.at += 1;
                    }
                }
            }
        }
    }

    /// Goes past a string or a character, whose `quote` is at `at`. One that is
    /// not ended ends with its line.
    fn skip_quoted(&mut self, quote: u8) {
        self.at += 1;
        while self.at < self.bytes.len() {
            match self.byte(0) {
                b'\\' => self.at += 2,
                b'\n' => return,
                byte => {
                    self.at += 1;
                    if byte == quote {
                        return;
                    }
                }
            }
        }
        self.at = self.bytes.len();
    }

    /// Goes past `"delimiter(…)delimiter"`, whose first quote is at `at`.
    fn skip_raw_string(&mut self) {
        let rest = &self.bytes[self.at + 1..];
        let Some(open) = rest.iter().position(|byte| *byte == b'(') else {
            return self.skip_quoted(b'"');
        };
        let end = [b")", &rest[..open], b"\""].concat();
        self.at += 1 + open;
        self.skip_to(&end);
    }

    /// Goes to the next token or directive.
    fn skip_blank(&mut self) {
        while self.at < self.bytes.len() {
            match (self.byte(0), self.byte(1)) {
                (b'\n', _) => {
                    self.is_line_start = true;
                    self.at += 1;
                }
                (b' ' | b'\t' | b'\r' | 0x0b | 0x0c, _) | (b'\\', b'\n' | b'\r') => self.at += 1,
                (b'/', b'/') => self.skip_line_comment(),
                (b'/', b'*') => {
                    self.at += 2;
                    self.skip_to(b"*/");
                }
                _ => return,
            }
        }
    }

    fn read(&mut self) -> Option<(Read, Range<usize>)> {
        self.skip_blank();
        let byte = *self.bytes.get(self.at)?;
        let start = self.at;
        if byte == b'#' && self.is_line_start {
            self.skip_directive();
            return Some((Read::Directive, start..self.at));
        }
        self.is_line_start = false;
        let token = match (byte, self.byte(1)) {
            (b'"' | b'\'', _) => {
                self.skip_quoted(byte);
                Token::Literal
            }
            (b':', b':') => {
                self.at += 2;
                Token::Scope
            }
            _ if is_word_byte(byte) => self.word(byte.is_ascii_digit()),
            _ => {
                self.at += 1;
                Token::Symbol(byte)
            }
        };
        Some((Read::Token(token), start..self.at))
    }

    /// Goes past a word, a number or a string with a prefix.
    fn word(&mut self, is_number: bool) -> Token {
        let start = self.at;
        while is_word_byte(self.byte(0))
            // `1'000`, `1.5`
            || is_number
                && matches!(self.byte(0), b'\'' | b'.')
                && is_word_byte(self.byte(1))
        {
            self.at += 1;
        }
        let word = &self.bytes[start..self.at];
        if self.byte(0) != b'"' || !STRING_PREFIXES.contains(&word) {
            return if is_number {
                Token::Literal
            } else {
                Token::Word
            };
        }
        if word.ends_with(b"R") {
            self.skip_raw_string();
        } else {
            self.skip_quoted(b'"');
        }
        Token::Literal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(source: &str) -> (Vec<&str>, Vec<(Directive, usize)>) {
        let code = Code::of(source);
        let texts = (0..code.tokens.len()).map(|at| code.text(at)).collect();
        let directives = code.directives.iter();
        (
            texts,
            directives.map(|(kind, _, at)| (*kind, *at)).collect(),
        )
    }

    #[test]
    fn comments_and_strings_hold_no_code() {
        for (source, texts) in [
            ("a /* { */ b // } /* c\nd", vec!["a", "b", "d"]),
            ("a // b \\\n c\nd", vec!["a", "d"]),
            ("\"/* a\" b '\"' c", vec!["\"/* a\"", "b", "'\"'", "c"]),
            ("u8\"a\\\"b\" c", vec!["u8\"a\\\"b\"", "c"]),
            ("R\"x(\")\" )x\" a", vec!["R\"x(\")\" )x\"", "a"]),
            ("PRId32\"b\"", vec!["PRId32", "\"b\""]),
            ("1'000 1.5f 0x1F a1", vec!["1'000", "1.5f", "0x1F", "a1"]),
            ("a::b:c", vec!["a", "::", "b", ":", "c"]),
            ("\"not ended\nb", vec!["\"not ended", "b"]),
            ("\"ends the file\\", vec!["\"ends the file\\"]),
            ("/* never ended", vec![]),
        ] {
            assert_eq!(read(source).0, texts, "{source}");
        }
    }

    #[test]
    fn directives_are_told_by_their_first_word() {
        let source = "\
#ifdef A // it's /* here
a
# elif defined(B) && \\
  C
b
  #else
c
#endif /* over
two lines */ d
#define E \"/*\" '
#error Don't
#
e
";
        let (texts, directives) = read(source);
        assert_eq!(texts, ["a", "b", "c", "e"]);
        assert_eq!(
            directives,
            [
                (Directive::If, 0),
                (Directive::Else, 1),
                (Directive::Else, 2),
                (Directive::EndIf, 3),
                (Directive::Other, 3),
                (Directive::Other, 3),
                (Directive::Other, 3),
            ]
        );
    }
}
