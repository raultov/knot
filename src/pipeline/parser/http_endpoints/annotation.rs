//! Text-level reading of Java/Kotlin annotations and the compile-time
//! string expressions they carry: literals, `+` concatenation, arrays
//! (`{..}`, `[..]`, `arrayOf(..)`), constant names and enum values.

use std::collections::HashMap;
use std::ops::Range;
use std::str::Chars;

/// Compile-time string constants: `NAME` and `Owner.NAME` → value.
pub(crate) type StringConstants = HashMap<String, String>;

/// The language a text is written in, which tells what its strings and its
/// comments hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JvmLanguage {
    Java,
    Kotlin,
}

impl JvmLanguage {
    /// The language of the entities whose `language` is `name`.
    pub fn of(name: &str) -> Self {
        match name {
            "kotlin" => Self::Kotlin,
            _ => Self::Java,
        }
    }
}

/// One annotation: its simple name and its arguments, each with its
/// attribute name when written `name = value`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Annotation {
    pub name: String,
    pub args: Vec<(Option<String>, String)>,
    language: JvmLanguage,
}

impl Annotation {
    /// Every string attribute `keys` denotes: one per array element. A part
    /// that cannot be evaluated (a constant declared in another file, a
    /// method call, a property of the configuration) is kept as
    /// `<expression>`.
    pub fn strings(&self, keys: &[&str], constants: &StringConstants) -> Option<Vec<String>> {
        let elements = array_elements(self.arg(keys)?);
        let values = elements
            .into_iter()
            .map(|element| eval_concatenation(element, self.language, constants));
        Some(values.collect())
    }

    /// The first string of an attribute that may name properties of the
    /// configuration (`url = "${billing.url}"`), which are kept as they are
    /// written, to be read from it.
    pub fn property(&self, keys: &[&str], constants: &StringConstants) -> Option<String> {
        let element = array_elements(self.arg(keys)?).into_iter().next()?;
        Some(concatenate(element, self.language, constants))
    }

    /// The raw expression of attribute `key`; the positional argument
    /// stands for `value`.
    pub fn arg(&self, keys: &[&str]) -> Option<&str> {
        self.args
            .iter()
            .find(|(key, _)| match key {
                Some(key) => keys.contains(&key.as_str()),
                None => keys.contains(&"value"),
            })
            .map(|(_, expr)| expr.as_str())
    }
}

/// `@Name`, `@pkg.Name(args)` → [`Annotation`]; `None` for anything else.
pub(crate) fn parse_annotation(text: &str, language: JvmLanguage) -> Option<Annotation> {
    let (code, _) = mask_comments(text, language);
    let body = code.trim().strip_prefix('@')?;
    let name_end = body
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.' || c == '$'))
        .unwrap_or(body.len());
    let name = body[..name_end].rsplit('.').next()?.to_string();
    if name.is_empty() {
        return None;
    }
    let rest = body[name_end..].trim_start();
    let args = match rest.strip_prefix('(') {
        Some(inner) => {
            let close = group_end(inner, ')')?;
            split_top_level(&inner[..close], ',')
                .into_iter()
                .filter(|arg| !arg.trim().is_empty())
                .map(named_argument)
                .collect()
        }
        None => Vec::new(),
    };
    Some(Annotation {
        name,
        args,
        language,
    })
}

/// `key = expr` → (`Some(key)`, `expr`); anything else is positional.
fn named_argument(arg: &str) -> (Option<String>, String) {
    let arg = arg.trim();
    let key_end = arg
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(arg.len());
    let rest = arg[key_end..].trim_start();
    if key_end > 0 && rest.starts_with('=') && !rest.starts_with("==") {
        return (
            Some(arg[..key_end].to_string()),
            rest[1..].trim().to_string(),
        );
    }
    (None, arg.to_string())
}

/// `code` with every comment blanked out (line breaks kept), so nothing in
/// them is read as code, and the ranges of its string literals.
pub(super) fn mask_comments(code: &str, language: JvmLanguage) -> (String, Vec<Range<usize>>) {
    let mut out = String::with_capacity(code.len());
    let mut literals = Vec::new();
    let mut chars = code.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if let Some(length) = comment_length(&code[i..], language) {
            let comment = &code[i..i + length];
            out.extend(comment.chars().map(|c| if c == '\n' { '\n' } else { ' ' }));
            while chars.next_if(|(j, _)| *j < i + length).is_some() {}
        } else if c == '"' || c == '\'' {
            let mut literal = chars.clone();
            skip_literal(code, i, &mut literal);
            let end = literal.peek().map_or(code.len(), |(j, _)| *j);
            let start = out.len();
            out.push_str(&code[i..end]);
            literals.push(start..out.len());
            chars = literal;
        } else {
            out.push(c);
        }
    }
    (out, literals)
}

/// The length of the comment `text` starts with, if it does. Those of Kotlin
/// nest.
fn comment_length(text: &str, language: JvmLanguage) -> Option<usize> {
    if text.starts_with("//") {
        return Some(text.find('\n').unwrap_or(text.len()));
    }
    let mut rest = text.strip_prefix("/*")?;
    let mut open = 1usize;
    while open > 0 && !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("*/") {
            open -= 1;
            rest = after;
        } else if let Some(after) = rest.strip_prefix("/*")
            && language == JvmLanguage::Kotlin
        {
            open += 1;
            rest = after;
        } else {
            let mut chars = rest.chars();
            chars.next();
            rest = chars.as_str();
        }
    }
    Some(text.len() - rest.len())
}

/// Index of the `close` delimiter ending the group `text` follows.
pub(super) fn group_end(text: &str, close: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' | '\'' => skip_literal(text, i, &mut chars),
            c if c == close && depth == 0 => return Some(i),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

/// Index of the first `target` of `chars` that no `nest` opened before
/// it: `chars` forward finds a group's closing delimiter, reversed its
/// opening one.
pub(super) fn unmatched(
    chars: impl Iterator<Item = (usize, char)>,
    nest: char,
    target: char,
) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in chars {
        if c == nest {
            depth += 1;
        } else if c == target {
            if depth == 0 {
                return Some(i);
            }
            depth -= 1;
        }
    }
    None
}

/// Advance `chars` past the string or char literal opening at `start`.
fn skip_literal(
    text: &str,
    start: usize,
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
) {
    let Some(quote) = text[start..].chars().next() else {
        return;
    };
    if quote == '"' && text[start..].starts_with("\"\"\"") {
        chars.next();
        chars.next();
        while let Some((i, _)) = chars.next() {
            if text[i..].starts_with("\"\"\"") {
                chars.next();
                chars.next();
                return;
            }
        }
        return;
    }
    while let Some((_, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            c if c == quote => return,
            _ => {}
        }
    }
}

/// Split `text` on `sep` outside literals, parentheses, brackets and braces.
pub(super) fn split_top_level(text: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' | '\'' => skip_literal(text, i, &mut chars),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            c if c == sep && depth == 0 => {
                parts.push(&text[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

/// The elements of an array expression (`{a, b}`, `[a, b]`,
/// `arrayOf(a, b)`), or the expression itself when it is not an array.
fn array_elements(expr: &str) -> Vec<&str> {
    let expr = expr.trim();
    let inner = expr
        .strip_prefix('{')
        .and_then(|e| e.strip_suffix('}'))
        .or_else(|| expr.strip_prefix('[').and_then(|e| e.strip_suffix(']')))
        .or_else(|| {
            expr.strip_prefix("arrayOf(")
                .and_then(|e| e.strip_suffix(')'))
        });
    match inner {
        Some(inner) => split_top_level(inner, ',')
            .into_iter()
            .filter(|e| !e.trim().is_empty())
            .collect(),
        None => vec![expr],
    }
}

/// `"/a" + BASE + "/b"` → the concatenated value. What cannot be evaluated,
/// a property of the configuration included, is `<expression>`.
pub(crate) fn eval_concatenation(
    expr: &str,
    language: JvmLanguage,
    constants: &StringConstants,
) -> String {
    let value = concatenate(expr, language, constants);
    let mut out = String::with_capacity(value.len());
    let mut rest = value.as_str();
    while let Some((before, inner)) = rest.split_once("${")
        && let Some((property, after)) = inner.split_once('}')
    {
        out.extend([before, "<", property, ">"]);
        rest = after;
    }
    out + rest
}

/// [`eval_concatenation`] with the properties of the configuration as they are
/// written.
fn concatenate(expr: &str, language: JvmLanguage, constants: &StringConstants) -> String {
    split_top_level(expr, '+')
        .into_iter()
        .map(|term| eval_term(term.trim(), language, constants))
        .collect()
}

fn eval_term(term: &str, language: JvmLanguage, constants: &StringConstants) -> String {
    if let Some(parts) = literal_parts(term, language) {
        return parts
            .into_iter()
            .map(|part| match part {
                LiteralPart::Text(text) => text,
                LiteralPart::Template(expr) => concatenate(expr, language, constants),
            })
            .collect();
    }
    if is_qualified_name(term) {
        return lookup_constant(term, constants).unwrap_or_else(|| format!("<{term}>"));
    }
    format!("<{term}>")
}

/// A part of a string.
pub(super) enum LiteralPart<'a> {
    /// Its escapes decoded.
    Text(String),
    /// The expression of a Kotlin template: `BASE` for `$BASE`, `Api.BASE` for
    /// `${Api.BASE}`.
    Template(&'a str),
}

/// The parts of the `"..."`, `"""..."""` or `'.'` literal `term` is.
///
/// A `$` starts a template in Kotlin only, when it is not escaped and as many
/// come together as there are before the string, one when there are none:
/// `$$"/$metadata/$$BASE"` (issue #275).
pub(super) fn literal_parts(term: &str, language: JvmLanguage) -> Option<Vec<LiteralPart<'_>>> {
    let quoted = term.trim_start_matches('$');
    let dollars = (term.len() - quoted.len()).max(1);
    let between = |quotes: &str| quoted.strip_prefix(quotes)?.strip_suffix(quotes);
    let raw = between("\"\"\"");
    let content = raw
        .or_else(|| between("\""))
        .or_else(|| between("'"))
        .filter(|_| language == JvmLanguage::Kotlin || quoted == term)?;
    let mut parts = Vec::new();
    let mut text = String::with_capacity(content.len());
    let mut chars = content.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' if raw.is_none() => text.extend(escaped(&mut chars)),
            '$' if language == JvmLanguage::Kotlin => {
                let after = chars.as_str().trim_start_matches('$');
                let together = 1 + chars.as_str().len() - after.len();
                let template = template(after).filter(|_| together >= dollars);
                let of_template = template.map_or(0, |_| dollars);
                text.extend(std::iter::repeat_n('$', together - of_template));
                chars = after.chars();
                if let Some((expr, after)) = template {
                    parts.push(LiteralPart::Text(std::mem::take(&mut text)));
                    parts.push(LiteralPart::Template(expr));
                    chars = after.chars();
                }
            }
            c => text.push(c),
        }
    }
    parts.push(LiteralPart::Text(text));
    Some(parts)
}

/// The character an escape stands for, `chars` being after its `\`.
fn escaped(chars: &mut Chars<'_>) -> Option<char> {
    match chars.next()? {
        'n' => Some('\n'),
        't' => Some('\t'),
        'u' => {
            let code = chars.as_str().trim_start_matches('u');
            let (digits, after) = code.split_at_checked(4)?;
            *chars = after.chars();
            char::from_u32(u32::from_str_radix(digits, 16).ok()?)
        }
        other => Some(other),
    }
}

/// The expression of the template whose `$` are before `text`, `{` and `}`
/// aside, and what comes after it.
fn template(text: &str) -> Option<(&str, &str)> {
    if let Some(braced) = text.strip_prefix('{') {
        let end = group_end(braced, '}')?;
        return Some((&braced[..end], &braced[end + 1..]));
    }
    let end = text
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    let is_name = text.starts_with(|c: char| c.is_alphabetic() || c == '_');
    is_name.then(|| text.split_at(end))
}

/// `NAME`, `Owner.NAME`, `pkg.Owner.NAME`.
pub(super) fn is_qualified_name(term: &str) -> bool {
    !term.is_empty()
        && term.split('.').all(|s| {
            s.chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_')
        })
        && term
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '.' || c == '$')
}

/// A constant by its last two segments (`Owner.NAME`), then by name.
pub(super) fn lookup_constant(name: &str, constants: &StringConstants) -> Option<String> {
    let mut segments = name.rsplit('.');
    let last = segments.next()?;
    if let Some(owner) = segments.next()
        && let Some(value) = constants.get(&format!("{owner}.{last}"))
    {
        return Some(value.clone());
    }
    constants.get(last).cloned()
}

/// Last segment of every element: `RequestMethod.GET` → `GET`,
/// `{RequestMethod.GET, POST}` → `GET`, `POST`.
pub(crate) fn eval_identifiers(expr: &str) -> Vec<String> {
    array_elements(expr)
        .into_iter()
        .filter_map(|element| {
            let element = element.trim();
            is_qualified_name(element)
                .then(|| element.rsplit('.').next().unwrap_or(element).to_string())
        })
        .collect()
}
