//! The messages and the methods of Objective-C among the tokens of a text.

use std::iter::successors;

use super::super::conditionals::Branches;
use super::super::tokens::{Code, Token};

/// The words an expression may follow, unlike the name of a value.
const BEFORE_EXPRESSION: [&str; 10] = [
    "case",
    "co_await",
    "co_return",
    "co_yield",
    "do",
    "else",
    "in",
    "return",
    "sizeof",
    "throw",
];

/// The tokens of a text, with the one closing each bracket.
pub(super) struct Tokens<'s> {
    pub code: Code<'s>,
    /// For each token, the one closing the bracket it opens, or itself.
    closed_by: Vec<usize>,
}

/// One part of a selector: `startWithSpeed:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Part {
    /// Its name, which `:(int)size` lacks.
    pub name: Option<usize>,
    /// Its `:`, which the name of a method without arguments lacks.
    pub colon: Option<usize>,
}

/// `[receiver part:argument part:argument]`.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Message {
    /// The token after its receiver.
    pub receiver_end: usize,
    /// Whether the receiver is no operand on its own, `(Motor *)value`.
    pub is_prefixed: bool,
    pub parts: Vec<Part>,
    /// Its `]`.
    pub end: usize,
}

/// The tokens opening and closing a group.
type Brackets = (usize, usize);

/// The brackets of a type, and the name of what is of it.
type Parameter = (Option<Brackets>, usize);

/// `- (type)part:(type)name part:(type)name`.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Method {
    /// The brackets of the type it returns.
    pub returned: Option<Brackets>,
    pub parts: Vec<Part>,
    /// The brackets of the type of each parameter, and its name.
    pub parameters: Vec<Parameter>,
    /// The token after its last parameter.
    pub end: usize,
}

impl<'s> Tokens<'s> {
    pub(super) fn of(source: &'s str) -> Self {
        let code = Code::of(source);
        let mut closed_by: Vec<usize> = (0..code.tokens.len()).collect();
        // For each bracket, the one around it.
        let mut around = vec![None; code.tokens.len()];
        let mut innermost = None;
        let mut branches = Branches::default();
        for (at, (token, _)) in code.tokens.iter().enumerate() {
            branches.read_before(at, &code, &mut innermost);
            let opening = match token {
                Token::Symbol(b'(' | b'[' | b'{') => {
                    around[at] = innermost.replace(at);
                    continue;
                }
                Token::Symbol(b')') => b'(',
                Token::Symbol(b']') => b'[',
                Token::Symbol(b'}') => b'{',
                _ => continue,
            };
            // What is left open inside is closed with it.
            let mut open = successors(innermost, |bracket: &usize| around[*bracket]);
            if let Some(bracket) = open.find(|bracket| code.is_symbol(*bracket, opening)) {
                // Another branch of a conditional may have closed it.
                if closed_by[bracket] == bracket {
                    closed_by[bracket] = at;
                }
                innermost = around[bracket];
            }
        }
        Self { code, closed_by }
    }

    pub(super) fn is(&self, at: usize, symbol: u8) -> bool {
        self.code.is_symbol(at, symbol)
    }

    pub(super) fn is_word(&self, at: usize) -> bool {
        self.code.token(at) == Some(Token::Word)
    }

    /// The token closing the bracket `at`, if it is one that is closed.
    pub(super) fn closing(&self, at: usize) -> Option<usize> {
        self.closed_by.get(at).copied().filter(|end| *end > at)
    }

    /// The token after the angle brackets opened at token `at`: `<Startable>`.
    pub(super) fn after_angles(&self, at: usize) -> Option<usize> {
        if !self.is(at, b'<') {
            return None;
        }
        let mut depth = 0_usize;
        let mut end = at;
        loop {
            match self.code.token(end)? {
                Token::Symbol(b'<') => depth += 1,
                Token::Symbol(b'>') => depth -= 1,
                Token::Symbol(b'(') => end = self.closing(end)?,
                Token::Word
                | Token::Literal
                | Token::Scope
                | Token::Symbol(b'*' | b',' | b'^' | b':') => {}
                Token::Symbol(_) => return None,
            }
            if depth == 0 {
                return Some(end + 1);
            }
            end += 1;
        }
    }

    /// Whether a value ends with token `at`: what follows is an operator.
    pub(super) fn ends_value(&self, at: usize) -> bool {
        match self.code.token(at) {
            Some(Token::Word) => !BEFORE_EXPRESSION.contains(&self.code.text(at)),
            Some(Token::Literal | Token::Symbol(b')' | b']')) => true,
            _ => false,
        }
    }

    /// The token after the operand starting at token `at`, and whether it is
    /// one on its own.
    fn after_operand(&self, at: usize, end: usize) -> Option<(usize, bool)> {
        if at >= end {
            return None;
        }
        let prefixed = |at: usize| self.after_operand(at, end).map(|(after, _)| (after, true));
        let after = match self.code.token(at)? {
            Token::Symbol(b'*' | b'&' | b'!' | b'-' | b'+' | b'~') => return prefixed(at + 1),
            Token::Symbol(b'(') => {
                let after = self.closing(at)? + 1;
                if self.is_cast_before(after, end) {
                    return prefixed(after);
                }
                after
            }
            Token::Symbol(b'[') => self.closing(at)? + 1,
            Token::Symbol(b'@') => self.after_literal(at),
            Token::Symbol(b'^') => self.after_block(at)?,
            Token::Word => match self.after_angles(at + 1) {
                // `[Context<Base>::get() start]`
                Some(after)
                    if matches!(self.code.token(after), Some(Token::Word | Token::Scope)) =>
                {
                    after
                }
                _ => at + 1,
            },
            Token::Literal | Token::Scope => at + 1,
            Token::Symbol(_) => return None,
        };
        Some((self.after_members(after), false))
    }

    /// Whether what token `after` starts is the value of a cast ending before
    /// it, in a message ending at token `end`.
    fn is_cast_before(&self, after: usize, end: usize) -> bool {
        match self.code.token(after) {
            // `(motor) start]`, `(motor) startWithSpeed:`
            Some(Token::Word) => after + 1 < end && !self.is(after + 1, b':'),
            Some(Token::Literal | Token::Symbol(b'@' | b'^')) => true,
            Some(Token::Symbol(b'[')) => self.message(after).is_some(),
            _ => false,
        }
    }

    /// The token after `.pump`, `->pump`, `(speed)`, `[0]` and `::pump`.
    fn after_members(&self, at: usize) -> usize {
        let mut at = at;
        loop {
            at = match self.code.token(at) {
                Some(Token::Symbol(b'.') | Token::Scope) if self.is_word(at + 1) => at + 2,
                Some(Token::Symbol(b'-')) if self.is(at + 1, b'>') && self.is_word(at + 2) => {
                    at + 3
                }
                Some(Token::Symbol(b'(' | b'[')) => match self.closing(at) {
                    Some(end) => end + 1,
                    None => return at,
                },
                _ => return at,
            }
        }
    }

    /// The token after the literal the `@` at token `at` starts.
    fn after_literal(&self, at: usize) -> usize {
        match self.code.token(at + 1) {
            Some(Token::Symbol(b'(' | b'[' | b'{')) => {
                self.closing(at + 1).map_or(at + 2, |end| end + 1)
            }
            Some(Token::Word) if self.is(at + 2, b'(') => {
                self.closing(at + 2).map_or(at + 2, |end| end + 1)
            }
            Some(Token::Literal) => {
                let mut end = at + 2;
                while self.code.token(end) == Some(Token::Literal) || self.is(end, b'@') {
                    end += 1;
                }
                end
            }
            _ => at + 2,
        }
    }

    /// The `(` of the parameters of the block starting at token `at`, if it has
    /// some, and its `{`.
    pub(super) fn block(&self, at: usize) -> Option<(Option<usize>, usize)> {
        let mut next = at + 1;
        loop {
            match self.code.token(next)? {
                Token::Symbol(b'{') => return Some((None, next)),
                Token::Symbol(b'(') => {
                    let body = self.closing(next)? + 1;
                    return self.is(body, b'{').then_some((Some(next), body));
                }
                Token::Symbol(b'<') => next = self.after_angles(next)?,
                Token::Word | Token::Scope | Token::Symbol(b'*') => next += 1,
                _ => return None,
            }
        }
    }

    fn after_block(&self, at: usize) -> Option<usize> {
        Some(self.closing(self.block(at)?.1)? + 1)
    }

    /// The message the `[` at token `at` starts, which may be that of a
    /// subscript, of a lambda or of an attribute.
    pub(super) fn message(&self, at: usize) -> Option<Message> {
        let end = self.closing(at).filter(|_| self.is(at, b'['))?;
        let before = at.checked_sub(1);
        let follows_name = |before: usize| {
            self.is_word(before) && self.ends_value(before) || self.is(before, b']')
        };
        if before.is_some_and(follows_name) {
            return None;
        }
        let (receiver_end, is_prefixed) = self.after_operand(at + 1, end)?;
        let is_unary = self.is_word(receiver_end) && receiver_end + 1 == end;
        // `f()[(int)index]`
        let is_group = self.closing(at + 1).map(|close| close + 1) == Some(receiver_end);
        let is_index =
            is_group && self.is(at + 1, b'(') && before.is_some_and(|it| self.is(it, b')'));
        let parts = if is_unary && !is_index {
            vec![Part {
                name: Some(receiver_end),
                colon: None,
            }]
        } else {
            self.parts(receiver_end, end)?
        };
        Some(Message {
            receiver_end,
            is_prefixed,
            parts,
            end,
        })
    }

    /// The parts of the selector of the message whose arguments are from token
    /// `at` to token `end`.
    fn parts(&self, at: usize, end: usize) -> Option<Vec<Part>> {
        let first = at + usize::from(self.is_word(at));
        if !self.is(first, b':') || first >= end {
            return None;
        }
        let mut parts = vec![Part {
            name: (first > at).then_some(at),
            colon: Some(first),
        }];
        // The colons of `ready ? a : b` are of no selector.
        let mut conditions = 0_usize;
        let (mut last, mut next) = (first, first + 1);
        while next < end {
            match self.code.token(next)? {
                Token::Symbol(b'(' | b'[' | b'{') => next = self.closing(next)?,
                Token::Symbol(b'?') => conditions += 1,
                Token::Symbol(b':') if conditions > 0 => conditions -= 1,
                Token::Symbol(b':') => {
                    let is_name =
                        next > last + 2 && self.is_word(next - 1) && self.ends_argument(next - 2);
                    parts.push(Part {
                        name: is_name.then_some(next - 1),
                        colon: Some(next),
                    });
                    last = next;
                }
                _ => {}
            }
            next += 1;
        }
        Some(parts)
    }

    /// Whether an argument may end with token `at`: the word after it is then
    /// the next part of the selector.
    fn ends_argument(&self, at: usize) -> bool {
        let is_next_to = |at: usize| self.code.bytes(at).end == self.code.bytes(at + 1).start;
        match self.code.token(at) {
            // `i++`, unlike `i + +j`, `i++ + j` and `(int)++i`
            Some(Token::Symbol(sign @ (b'+' | b'-'))) => {
                let is_double = self.is(at - 1, sign) && is_next_to(at - 1);
                let is_after_value = at > 1 && self.ends_value(at - 2);
                let is_of_cast = is_after_value && self.is(at - 2, b')') && is_next_to(at);
                is_double && is_after_value && !is_of_cast
            }
            // `1.`
            Some(Token::Symbol(b'.')) => {
                self.code.token(at - 1) == Some(Token::Literal) && is_next_to(at - 1)
            }
            Some(Token::Symbol(
                b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'<' | b'=' | b',' | b'!' | b'~' | b'?',
            )) => false,
            _ => true,
        }
    }

    /// The method whose type, or whose name, token `at` starts.
    pub(super) fn method(&self, at: usize) -> Option<Method> {
        let group = |at: usize| Some((at, self.closing(at).filter(|_| self.is(at, b'('))?));
        let returned = group(at);
        let mut next = returned.map_or(at, |(_, end)| end + 1);
        let mut method = Method {
            returned,
            parts: Vec::new(),
            parameters: Vec::new(),
            end: next,
        };
        loop {
            let name = self.is_word(next).then_some(next);
            let colon = next + usize::from(name.is_some());
            if !self.is(colon, b':') {
                // `foo::` is written with one sign.
                if method.parts.is_empty() {
                    let name = name?;
                    method.parts.push(Part {
                        name: Some(name),
                        colon: None,
                    });
                    method.end = name + 1;
                }
                return Some(method);
            }
            let written = group(colon + 1);
            let mut parameter = written.map_or(colon + 1, |(_, end)| end + 1);
            // `(id)__unused sender`
            while self.code.text(parameter).starts_with("__") && self.is_word(parameter + 1) {
                parameter += 1;
            }
            if !self.is_word(parameter) {
                return None;
            }
            method.parts.push(Part {
                name,
                colon: Some(colon),
            });
            method.parameters.push((written, parameter));
            next = parameter + 1;
            method.end = next;
        }
    }

    /// The selector `parts` are those of: `startWithSpeed:mode:`.
    pub(super) fn selector(&self, parts: &[Part]) -> String {
        let written = parts.iter().map(|part| {
            let name = part.name.map_or("", |name| self.code.text(name));
            let colon = if part.colon.is_some() { ":" } else { "" };
            format!("{name}{colon}")
        });
        written.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The selector of the message `text`, and its receiver.
    fn read(text: &str) -> Option<(String, String)> {
        let tokens = Tokens::of(text);
        let at = (0..tokens.code.tokens.len()).find(|at| tokens.is(*at, b'['))?;
        let message = tokens.message(at)?;
        let receiver = tokens.code.bytes(at + 1).start;
        let receiver = &text[receiver..tokens.code.bytes(message.receiver_end - 1).end];
        Some((tokens.selector(&message.parts), receiver.to_string()))
    }

    #[test]
    fn messages_are_read_with_their_receivers() {
        for (text, selector, receiver) in [
            ("[m start]", "start", "m"),
            ("[m startWithSpeed:3]", "startWithSpeed:", "m"),
            ("[m go:1 to:b]", "go:to:", "m"),
            ("[m go:a :b]", "go::", "m"),
            ("[m go:a ? b : c to:d]", "go:to:", "m"),
            ("[m log:@\"%@\", a, b]", "log:", "m"),
            ("[[M alloc]init]", "init", "[M alloc]"),
            ("[(M *)m start]", "start", "(M *)m"),
            ("[(m) start]", "start", "(m)"),
            ("[(M *)[a b] go:1]", "go:", "(M *)[a b]"),
            ("[self.a.b go]", "go", "self.a.b"),
            ("[a[0] go]", "go", "a[0]"),
            ("[p->q go]", "go", "p->q"),
            ("[^{ a(); } copy]", "copy", "^{ a(); }"),
            ("[@\"a\" length]", "length", "@\"a\""),
            ("[@[a, b] count]", "count", "@[a, b]"),
            ("[NSArray<M *> array]", "array", "NSArray<M *>"),
            ("return [m start]", "start", "m"),
            ("(id)[m start]", "start", "m"),
            ("[make(1) go:-a]", "go:", "make(1)"),
            ("[C<B>::get() go]", "go", "C<B>::get()"),
            // Issue #258: `++` and `--` end the value they follow.
            ("[m go:a++ to:b]", "go:to:", "m"),
            ("[m go:a-- to:b--]", "go:to:", "m"),
            ("[m go:a[0]++ to:b]", "go:to:", "m"),
            ("[m go:(*a)++ to:b]", "go:to:", "m"),
            ("[m go:a++ :b]", "go::", "m"),
            ("[m go:++a :b]", "go::", "m"),
            ("[m go:(int)++a :b]", "go::", "m"),
            ("[m go:a - -b :c]", "go::", "m"),
            ("[m go:a++ + b :c]", "go::", "m"),
            ("[m go:1. to:b]", "go:to:", "m"),
            // Issue #259: each branch opens what is closed once.
            (
                "[m go:^{\n#if A\nif (a) {\n#else\nif (b) {\n#endif\n} } to:c]",
                "go:to:",
                "m",
            ),
        ] {
            let expected = Some((selector.to_string(), receiver.to_string()));
            assert_eq!(read(text), expected, "{text}");
        }
    }

    #[test]
    fn other_brackets_are_no_messages() {
        for text in [
            "a[0]",
            "a[i + 1]",
            "a[(int)i]",
            "f()[(int)i]",
            "[&] { }",
            "[=, &a] { }",
            "[this] { }",
            "[a, b]() { }",
            "[[nodiscard]] int f();",
            "[[gnu::unused]] int a;",
            "[FIRST] = 1",
            "[a",
            "[a > b c]",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
    }

    #[test]
    fn methods_are_read_with_their_parameters() {
        for (text, selector, parameters) in [
            ("(void)start {", "start", vec![]),
            ("start;", "start", vec![]),
            ("(void)go:(int)a to:(M<P> *)b {", "go:to:", vec!["a", "b"]),
            ("(void)go:a :(int)b;", "go::", vec!["a", "b"]),
            ("(void)go:(id)__unused a;", "go:", vec!["a"]),
            ("(void)log:(id)format, ...;", "log:", vec!["format"]),
            ("(void)go:(void (^)(BOOL ok))done;", "go:", vec!["done"]),
        ] {
            let tokens = Tokens::of(text);
            let method = tokens.method(0).unwrap();
            let names = method
                .parameters
                .iter()
                .map(|(_, at)| tokens.code.text(*at));
            assert_eq!(names.collect::<Vec<_>>(), parameters, "{text}");
            assert_eq!(tokens.selector(&method.parts), selector, "{text}");
        }
    }
}
