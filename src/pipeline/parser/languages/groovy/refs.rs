//! The calls a Groovy file makes and the types it names.

use std::collections::HashMap;

use super::declarations::{Declared, is_reserved};
use super::tokens::{Code, Kind, Token};
use crate::models::{CREATION_RECEIVER, ReferenceIntent};
use crate::pipeline::parser::declared_types::{Root, jvm_type};
use crate::pipeline::parser::utils::is_capitalized;

/// The functions of the language a script calls on every other line.
const PRINTS: [&str; 3] = ["print", "printf", "println"];

/// How many names a path is followed through.
const MAX_PATH: usize = 32;

/// The references of a file, the byte each one is at, in order. `codes` are
/// those of the file and of what its strings interpolate.
pub(super) fn references(codes: &[Code<'_>], declared: &Declared) -> Vec<(usize, ReferenceIntent)> {
    let created = declared
        .created
        .iter()
        .map(|(body, created)| (body.start, created.as_str()))
        .collect();
    let mut found = Vec::new();
    for (index, code) in codes.iter().enumerate() {
        let scanner = Scanner {
            code,
            declared,
            // The strings declare nothing.
            is_name: if index == 0 { &declared.is_name } else { &[] },
            created: &created,
        };
        scanner.scan(&mut found);
    }
    found.sort_by_key(|(at, _)| *at);
    found
}

struct Scanner<'s, 'c> {
    code: &'c Code<'s>,
    declared: &'c Declared,
    is_name: &'c [bool],
    /// The type an anonymous class is made from, by the start of its body.
    created: &'c HashMap<usize, &'c str>,
}

/// A value a member is read from.
struct Value {
    root: Root,
    /// What is read from the root, the last one first: `c()`, `b`.
    path: Vec<String>,
    /// The index of its first token.
    first: usize,
}

impl Value {
    fn of(root: Root, first: usize) -> Self {
        Self {
            root,
            path: Vec::new(),
            first,
        }
    }
}

impl<'s> Scanner<'s, '_> {
    fn scan(&self, found: &mut Vec<(usize, ReferenceIntent)>) {
        for (at, token) in self.code.tokens.iter().enumerate() {
            let is_declared = self.is_name.get(at) == Some(&true);
            if token.kind != Kind::Word || is_declared {
                continue;
            }
            let intent = if token.text == "new" {
                self.creation(at)
            } else {
                self.call(at).or_else(|| self.type_reference(at))
            };
            found.extend(intent.map(|intent| (token.at, intent)));
        }
    }

    /// Whether the token at `at` is read from what precedes it.
    fn is_member(&self, at: usize) -> bool {
        self.code.before(at).is_some_and(|previous| {
            previous.kind == Kind::Symbol
                && matches!(
                    previous.text,
                    "." | "?." | "??." | "*." | ".&" | ".@" | "::"
                )
        })
    }

    /// Whether what `open` opens follows the token before it, as arguments and
    /// indexes do.
    fn is_attached(&self, open: usize) -> bool {
        !self.code.tokens[open].starts_line
    }

    fn line(&self, at: usize) -> usize {
        self.code.tokens[at].line
    }

    /// `new a.Repo(…)`, `Repo::new`.
    fn creation(&self, at: usize) -> Option<ReferenceIntent> {
        let (path, arg_count) = if self.is_member(at) {
            (self.path_before(at - 1)?, None)
        } else {
            let mut last = at + 1;
            let mut path = self.code.word(last)?.to_string();
            while self.code.is(last + 1, ".") && self.code.word(last + 2).is_some() {
                last += 2;
                path.push('.');
                path.push_str(self.code.tokens[last].text);
            }
            let open = if self.code.is(last + 1, "<") {
                self.code.after_type_arguments(last + 1)?
            } else {
                last + 1
            };
            // `new Repo[5]` makes none.
            if !self.code.is(open, "(") {
                return None;
            }
            (path, self.argument_count(open))
        };
        let (receiver, method) = match path.rsplit_once('.') {
            Some((qualifier, name)) => (format!("{CREATION_RECEIVER} {qualifier}"), name),
            None => (CREATION_RECEIVER.to_string(), path.as_str()),
        };
        Some(ReferenceIntent::Call {
            method: method.to_string(),
            receiver: Some(receiver),
            line: self.line(at),
            arg_count,
        })
    }

    /// The names separated by dots that end before `end`.
    fn path_before(&self, end: usize) -> Option<String> {
        let mut first = end.checked_sub(1)?;
        self.code.word(first)?;
        while self.is_member(first) && self.code.word(first.checked_sub(2)?).is_some() {
            first -= 2;
        }
        let names = (first..end).step_by(2);
        Some(
            names
                .map(|name| self.code.tokens[name].text)
                .collect::<Vec<_>>()
                .join("."),
        )
    }

    /// The call of what the word at `at` names: `find(id)`, `repo.save item`,
    /// `list.each { }`, `this.&find`.
    fn call(&self, at: usize) -> Option<ReferenceIntent> {
        let token = &self.code.tokens[at];
        let is_member = self.is_member(at);
        let previous = self.code.before(at);
        if !is_member {
            let is_annotation = previous.is_some_and(|previous| previous.is("@"));
            if is_annotation || is_reserved(token.text) || PRINTS.contains(&token.text) {
                return None;
            }
        }
        let is_pointer =
            is_member && previous.is_some_and(|previous| matches!(previous.text, ".&" | "::"));
        let value = is_member.then(|| self.value_before(at - 1));
        let next = self.code.get(at + 1).filter(|next| !next.starts_line);
        let arg_count = match next {
            _ if is_pointer => None,
            Some(next) if next.is("(") => self.argument_count(at + 1),
            Some(next) if next.is("{") && !is_capitalized(token.text) => Some(1),
            Some(next)
                if is_argument(next)
                    && self.takes_arguments(value.as_ref().map_or(at, |value| value.first), at) =>
            {
                None
            }
            _ => return None,
        };
        let receiver = value.map(|value| self.receiver(value));
        let types = &self.declared.types;
        Some(ReferenceIntent::Call {
            method: token.text.to_string(),
            receiver: types.of_object(receiver, token.text, token.at),
            line: token.line,
            arg_count,
        })
    }

    /// Whether the name at `at`, the last one of the path starting at `first`,
    /// may be called without parentheses: `save item`, `return find id`, but
    /// neither `Repo repo` nor the `with` of `mix sugar with milk`.
    fn takes_arguments(&self, first: usize, at: usize) -> bool {
        if is_capitalized(self.code.tokens[at].text) {
            return false;
        }
        let Some(previous) = self.code.before(first) else {
            return true;
        };
        self.code.tokens[first].starts_line
            || match previous.kind {
                // `if (x) save item`
                Kind::Symbol if previous.is(")") => self
                    .code
                    .opening(first - 1)
                    .and_then(|open| self.code.before(open))
                    .is_some_and(|control| {
                        matches!(control.text, "if" | "for" | "while") && control.kind == Kind::Word
                    }),
                Kind::Symbol => !matches!(previous.text, "," | "]" | "?" | "." | "@" | ">" | "<"),
                Kind::Word => matches!(
                    previous.text,
                    "return" | "else" | "do" | "in" | "throw" | "assert" | "case"
                ),
                _ => false,
            }
    }

    /// Number of arguments of the call whose `(` is at `open`; a trailing
    /// closure (`each(1) { … }`) is one more. `None` whenever the count is
    /// uncertain: named arguments (Groovy collects them into a single `Map`
    /// parameter), a spread (`*parts`), or a list nothing closes.
    fn argument_count(&self, open: usize) -> Option<usize> {
        let close = self.code.closing(open);
        self.code.get(close)?;
        let parts = self.code.parts(open);
        let is_uncertain = parts.iter().any(|part| {
            let first = &self.code.tokens[part.start];
            let is_named = matches!(first.kind, Kind::Word | Kind::Text)
                && part.len() > 1
                && self.code.is(part.start + 1, ":");
            first.is("*") || first.is("*:") || is_named
        });
        let has_closure = self.code.is(close + 1, "{") && self.is_attached(close + 1);
        (!is_uncertain).then(|| parts.len() + usize::from(has_closure))
    }

    /// What a call made on `value` carries as its receiver.
    fn receiver(&self, value: Value) -> String {
        let at = self.code.tokens[value.first].at;
        let types = &self.declared.types;
        if matches!(value.root, Root::Super) && value.path.is_empty() {
            // `new Thread() { void run() { super.run() } }`
            let body = types.class_at(at).map(|body| body.start);
            return match body.and_then(|start| self.created.get(&start)) {
                Some(created) => format!("super<{created}>"),
                None => "super".to_string(),
            };
        }
        match value.root {
            // `Flying.super.go()`
            Root::Named(name) if value.path.last().is_some_and(|read| read == "super") => {
                if value.path.len() == 1 {
                    format!("super@{name}")
                } else {
                    types.receiver_of(Root::Unknown, value.path, at)
                }
            }
            root => types.receiver_of(root, value.path, at),
        }
    }

    /// The value whose last token is before the dot at `dot`.
    fn value_before(&self, dot: usize) -> Value {
        let mut path = Vec::new();
        let mut dot = dot;
        loop {
            let last = dot.saturating_sub(1);
            // What is read of each element of a list.
            if dot == 0 || self.code.is(dot, "*.") || path.len() >= MAX_PATH {
                return Value {
                    root: Root::Unknown,
                    path,
                    first: last,
                };
            }
            let (name, is_called) = match self.ending_at(last) {
                Ending::Named { name, is_called } => (name, is_called),
                Ending::Value(value) => {
                    path.extend(value.path);
                    return Value { path, ..value };
                }
            };
            let text = self.code.tokens[name].text;
            if self.is_member(name) {
                match text {
                    // `Repo.class.getName()`
                    "class" if !is_called => return Value::of(Root::Literal, name),
                    // `Outer.this.go()`
                    "this" if !is_called => {}
                    _ if is_called => path.push(format!("{text}()")),
                    _ => path.push(text.to_string()),
                }
                dot = name - 1;
                continue;
            }
            let is_creation = self.code.before(name).is_some_and(|new| new.is_word("new"));
            let root = match text {
                _ if is_creation => {
                    // `new a.Repo().find()`: the path of the type is read as
                    // one of members, up to its constructor.
                    let mut created = text.to_string();
                    let mut is_called = is_called;
                    while !is_called && let Some(name) = path.pop() {
                        created.push('.');
                        created.push_str(name.trim_end_matches("()"));
                        is_called = name.ends_with("()");
                    }
                    Root::Of(jvm_type(&created))
                }
                _ if is_called => Root::Called(text.to_string()),
                "this" => Root::This(text.to_string()),
                "super" => Root::Super,
                "true" | "false" => Root::Literal,
                _ if is_reserved(text) => Root::Unknown,
                _ => Root::Named(text.to_string()),
            };
            return Value {
                root,
                path,
                first: name - usize::from(is_creation),
            };
        }
    }

    /// What the token at `last` ends: a name, a call to one, or a value of
    /// another kind.
    fn ending_at(&self, last: usize) -> Ending {
        let token = &self.code.tokens[last];
        let value = |root: Root, first: usize| Ending::Value(Value::of(root, first));
        let open = match token.kind {
            Kind::Word => {
                return Ending::Named {
                    name: last,
                    is_called: false,
                };
            }
            Kind::Text | Kind::Number => return value(Root::Literal, last),
            Kind::Symbol => match self.code.opening(last) {
                Some(open) => open,
                None => return value(Root::Unknown, last),
            },
        };
        let is_after_name = |at: usize| {
            self.is_attached(at)
                && at > 0
                && (self.code.word(at - 1))
                    .is_some_and(|w| !is_reserved(w) || self.is_member(at - 1))
        };
        match token.text {
            // `[1, 2].sum()`, or an element of what precedes it.
            "]" => {
                let is_index = is_after_name(open)
                    || self.is_attached(open)
                        && self.code.before(open).is_some_and(|previous| {
                            previous.kind == Kind::Symbol && matches!(previous.text, ")" | "]")
                        });
                if is_index {
                    value(Root::Unknown, self.first_of(open - 1))
                } else {
                    value(Root::Container, open)
                }
            }
            // `list.collect { it }.join()`, `list.inject(0) { }.abs()`
            "}" => {
                let called = if is_after_name(open) {
                    Some(open - 1)
                } else {
                    open.checked_sub(1)
                        .filter(|&close| self.is_attached(open) && self.code.is(close, ")"))
                        .and_then(|close| self.code.opening(close))
                        .filter(|&arguments| is_after_name(arguments))
                        .map(|arguments| arguments - 1)
                };
                match called {
                    Some(name) => Ending::Named {
                        name,
                        is_called: true,
                    },
                    None => value(Root::Unknown, open),
                }
            }
            _ if is_after_name(open) => Ending::Named {
                name: open - 1,
                is_called: true,
            },
            // `new Repo<Item>().find()`
            _ if self.is_attached(open) && open > 0 && self.code.is(open - 1, ">") => {
                match self.before_type_arguments(open - 1) {
                    Some(name) => Ending::Named {
                        name,
                        is_called: true,
                    },
                    None => value(Root::Unknown, open),
                }
            }
            _ => Ending::Value(self.parenthesized(open, last)),
        }
    }

    /// The first token of the value ending at `last`, as far as names lead.
    fn first_of(&self, last: usize) -> usize {
        match self.code.word(last) {
            Some(_) if self.is_member(last) => self.value_before(last - 1).first,
            _ => last,
        }
    }

    /// The name before the type arguments the `>` at `at` closes.
    fn before_type_arguments(&self, at: usize) -> Option<usize> {
        let mut depth = 0usize;
        for index in (at.saturating_sub(256)..=at).rev() {
            let token = &self.code.tokens[index];
            if token.is(">") {
                depth += 1;
            } else if token.is("<") {
                depth -= 1;
                if depth == 0 {
                    let name = index.checked_sub(1)?;
                    return self.code.word(name).map(|_| name);
                }
            }
        }
        None
    }

    /// `(repo)`, `((Repo) x)`, `(x as Repo)`, `(new Repo())`: the value of the
    /// expression between the parentheses.
    fn parenthesized(&self, open: usize, close: usize) -> Value {
        let unknown = || Value::of(Root::Unknown, open);
        if close <= open + 1 {
            return unknown();
        }
        // `x as Repo`
        let is_type_word = |index: usize| {
            let token = &self.code.tokens[index];
            token.kind == Kind::Word || token.is(".")
        };
        let mut first = close;
        while first > open + 1
            && is_type_word(first - 1)
            && !self.code.tokens[first - 1].is_word("as")
        {
            first -= 1;
        }
        let is_cast =
            first < close && first > open + 1 && self.code.tokens[first - 1].is_word("as");
        if is_cast {
            let path = self.path_before(close).as_deref().and_then(jvm_type);
            return Value::of(Root::Of(path), open);
        }
        // `(Repo) x`
        if self.code.is(open + 1, "(") {
            let end = self.code.closing(open + 1);
            let path = self.path_before(end).as_deref().and_then(jvm_type);
            let is_type = end + 1 < close && (open + 2..end).all(is_type_word);
            if is_type && path.is_some() {
                return Value::of(Root::Of(path), open);
            }
        }
        let inner = self.value_before(close);
        if inner.first == open + 1 {
            Value {
                first: open,
                ..inner
            }
        } else {
            unknown()
        }
    }

    /// The type the path starting at `at` names, when no call is made on it:
    /// `Repo repo`, `x as a.Repo`, `Repo.class`, `Color.RED`.
    fn type_reference(&self, at: usize) -> Option<ReferenceIntent> {
        if self.is_member(at) {
            return None;
        }
        let mut names = vec![self.code.tokens[at].text];
        let mut last = at;
        while self.code.is(last + 1, ".")
            && let Some(name) = self.code.word(last + 2)
            && names.len() < MAX_PATH
        {
            names.push(name);
            last += 2;
        }
        let first_type = names.iter().position(|name| is_capitalized(name))?;
        if last > at && self.call(last).is_some() {
            return None;
        }
        let is_constant = |name: &str| name.len() > 1 && !name.contains(char::is_lowercase);
        let nested = names[first_type + 1..]
            .iter()
            .take_while(|name| is_capitalized(name) && !is_constant(name))
            .count();
        let end = first_type + 1 + nested;
        // `MAX_SIZE` is one where only a type can be.
        let is_type_place = || {
            let is_after = self.code.before(at).is_some_and(|previous| {
                previous.is("@") || previous.is_word("as") || previous.is_word("instanceof")
            });
            let is_before = self.is_name.get(last + 1) == Some(&true)
                || self.code.is(last + 1, "<")
                || self.code.is(last + 1, "[") && self.code.is(last + 2, "]");
            is_after || is_before
        };
        // A parameter or a property may be capitalized too.
        let is_value = || {
            let types = &self.declared.types;
            first_type == 0 && types.is_local_value(names[0], self.code.tokens[at].at)
        };
        let may_be_constant = names.len() == 1 && is_constant(names[0]);
        if (may_be_constant || is_value()) && !is_type_place() {
            return None;
        }
        Some(ReferenceIntent::TypeReference {
            type_name: names[..end].join("."),
            line: self.line(at),
        })
    }
}

enum Ending {
    /// The name at the index `name`, or a call to it.
    Named {
        name: usize,
        is_called: bool,
    },
    Value(Value),
}

/// Whether `token` may be the first argument of a call without parentheses.
fn is_argument(token: &Token<'_>) -> bool {
    match token.kind {
        Kind::Text | Kind::Number => true,
        Kind::Word => {
            !is_reserved(token.text)
                || matches!(token.text, "new" | "this" | "true" | "false" | "null")
        }
        Kind::Symbol => false,
    }
}
