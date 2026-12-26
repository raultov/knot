//! What is around a token of a C or C++ text: the brackets it is in, and what
//! was read of its statement. Without a tree, a declaration is told from an
//! expression by it.

use super::gaps::TAKES_CONDITION;
use super::macros::is_name;
use super::tokens::{Code, TYPE_WORDS, Token};

/// What some brackets hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Around {
    /// The declarations of a namespace or of a class, or those of the file.
    Declarations,
    /// The statements of a function.
    Statements,
    /// The parameters of a function being declared.
    Parameters,
    /// The arguments of a call, or a condition.
    Arguments,
    /// The size of an array, or an index of one.
    Index,
    /// The values of a list, or those of an `enum`.
    Values,
}

impl Around {
    fn is_in_braces(self) -> bool {
        matches!(self, Self::Declarations | Self::Statements | Self::Values)
    }
}

/// What was read of a statement.
#[derive(Clone, Copy, Debug, Default)]
struct Statement {
    /// Its first token.
    start: usize,
    /// What the braces hold that follow the `class`, the `enum` or the
    /// `namespace` it has.
    body: Option<Around>,
    /// Whether what it has is a type, after which come names: `struct {} a;`.
    is_type: bool,
    has_parameters: bool,
    has_value: bool,
    /// Whether it is a constructor whose fields are being initialized.
    initializes: bool,
    /// Whether the next braces are those of a lambda.
    is_lambda: bool,
    /// How many `?` it has whose `:` is not read.
    questions: usize,
}

#[derive(Clone, Copy, Debug)]
struct Bracket {
    /// The token it is.
    at: usize,
    holds: Around,
    /// What was read before it, unless the statement ends with it.
    statement: Option<Statement>,
}

/// The code read up to some place.
#[derive(Clone, Debug)]
pub(super) struct State {
    /// The brackets open, the outermost first.
    open: Vec<Bracket>,
    /// The fewest there were since [`Self::branch`].
    fewest_open: usize,
    statement: Statement,
    /// Whether a statement, a declaration or a value of a list may start.
    pub is_boundary: bool,
    /// The last token read.
    pub last: Option<usize>,
    /// What the brackets closed by it held.
    pub closed: Option<Around>,
    /// The token that opened them.
    opened_at: usize,
    /// The first token after the name of an operator or the parameters of a
    /// template, which are read as one.
    read_until: usize,
    /// Whether what was read of the statement is what a declaration comes
    /// after: `template <typename T>`, `[[nodiscard]]`.
    is_prefix: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: Vec::new(),
            fewest_open: 0,
            statement: Statement::default(),
            is_boundary: true,
            last: None,
            closed: None,
            opened_at: 0,
            read_until: 0,
            is_prefix: false,
        }
    }
}

/// The words a statement goes on after.
const OPENS_STATEMENT: [&str; 3] = ["do", "else", "try"];

/// The words whose brackets are not the parameters of a function.
const TAKES_GROUP: [&str; 13] = [
    "__attribute",
    "__attribute__",
    "__declspec",
    "_Atomic",
    "alignas",
    "asm",
    "decltype",
    "explicit",
    "noexcept",
    "requires",
    "static_assert",
    "throw",
    "typeof",
];

impl State {
    /// What holds the next token.
    pub(super) fn around(&self) -> Around {
        self.open
            .last()
            .map_or(Around::Declarations, |bracket| bracket.holds)
    }

    /// Whether the next token is among declarations or statements.
    pub(super) fn is_in_block(&self) -> bool {
        matches!(self.around(), Around::Declarations | Around::Statements)
    }

    /// Whether the brackets the next token is in are among declarations or
    /// statements.
    pub(super) fn is_in_block_around(&self) -> bool {
        let around = self.open.iter().rev().nth(1);
        let around = around.map_or(Around::Declarations, |bracket| bracket.holds);
        !self.open.is_empty() && matches!(around, Around::Declarations | Around::Statements)
    }

    /// Whether the next token may start a declaration or a statement.
    pub(super) fn starts_statement(&self) -> bool {
        (self.is_boundary || self.is_prefix) && self.is_in_block()
    }

    /// The first token of the statement being read.
    pub(super) fn start_of_statement(&self) -> usize {
        self.statement.start
    }

    /// Whether the next token is one of the body of a class.
    pub(super) fn is_in_class(&self) -> bool {
        self.open.last().is_some_and(|bracket| {
            let class = bracket.statement.filter(|statement| statement.is_type);
            bracket.holds == Around::Declarations && class.is_some()
        })
    }

    /// Whether `name` is that of the class whose body the next token is in:
    /// what is declared by it is a constructor.
    pub(super) fn is_name_of_class(&self, code: &Code<'_>, name: &str) -> bool {
        let class = self.open.last().filter(|_| self.is_in_class());
        class.is_some_and(|bracket| {
            let start = bracket.statement.map_or(bracket.at, |class| class.start);
            let mut head = (start..bracket.at).take_while(|at| !code.is_symbol(*at, b':'));
            head.any(|at| code.text(at) == name)
        })
    }

    /// Whether the next token is one of the values of an `enum`.
    pub(super) fn is_in_enum(&self) -> bool {
        self.open.last().is_some_and(|bracket| {
            let values = bracket.statement.filter(|statement| statement.is_type);
            bracket.holds == Around::Values && values.is_some()
        })
    }

    /// Whether the next token is in the first brackets of a declaration, which
    /// are those of a function or of a macro before it.
    pub(super) fn is_in_declaration(&self) -> bool {
        let mut open = self.open.iter().rev().map(|bracket| bracket.holds);
        matches!(open.next(), Some(Around::Parameters | Around::Arguments))
            && matches!(open.next(), None | Some(Around::Declarations))
    }

    /// The token that opened the brackets the next one is in.
    pub(super) fn opened(&self) -> Option<usize> {
        self.open.last().map(|bracket| bracket.at)
    }

    /// Whether the statement being read is a `typedef`.
    pub(super) fn is_in_typedef(&self, code: &Code<'_>) -> bool {
        !self.is_boundary && self.is_in_block() && code.text(self.statement.start) == "typedef"
    }

    /// Whether the statement being read may be the field of a class.
    pub(super) fn is_field(&self) -> bool {
        let statement = &self.statement;
        self.is_in_class()
            && statement.body.is_none()
            && !statement.has_parameters
            && !statement.has_value
    }

    /// Whether the next token is one of the parameters of a function whose
    /// type is written: not of a macro, `REGISTER(name)`.
    pub(super) fn is_in_parameters(&self) -> bool {
        self.open.last().is_some_and(|bracket| {
            let start = bracket.statement.map(|statement| statement.start);
            bracket.holds == Around::Parameters && start.is_some_and(|start| start + 1 < bracket.at)
        })
    }

    /// Whether braces opened by the next token are those of a function.
    pub(super) fn opens_function(&self, code: &Code<'_>) -> bool {
        self.statement.has_parameters && self.held_by_braces(code).0 == Around::Statements
    }

    /// Whether the statement being read has the parameters of a function.
    pub(super) fn has_parameters(&self) -> bool {
        self.statement.has_parameters
    }

    /// Whether the statement being read has given something a value.
    pub(super) fn has_value(&self) -> bool {
        self.statement.has_value
    }

    /// Whether what was closed last is the list of values something is given,
    /// or the arguments of a call.
    pub(super) fn follows_whole_value(&self, code: &Code<'_>) -> bool {
        match self.closed {
            Some(Around::Values) => self.statement.has_value && self.is_in_block(),
            Some(Around::Arguments) => {
                // `run(x)`, and not the condition of `if LIKELY(ready)`
                let is_call = |name: usize| {
                    let before = name.checked_sub(1).map_or("", |before| code.text(before));
                    is_name(code, name) && !TAKES_CONDITION.contains(&before)
                };
                self.last_is(code, b')') && self.opened_at.checked_sub(1).is_some_and(is_call)
            }
            _ => false,
        }
    }

    /// Whether what was closed last is the body of a type, whose names follow.
    pub(super) fn follows_type(&self) -> bool {
        self.statement.is_type
            && matches!(self.closed, Some(Around::Declarations | Around::Values))
            && !self.is_boundary
    }

    /// The state a branch of a conditional found in this one starts with.
    pub(super) fn branch(&self) -> Self {
        Self {
            fewest_open: self.open.len(),
            ..self.clone()
        }
    }

    /// Whether the code read from `start` on closes what it opens, and
    /// nothing else.
    pub(super) fn is_balanced_since(&self, start: &Self) -> bool {
        self.open.len() == start.open.len() && self.fewest_open >= start.open.len()
    }

    /// Goes on after a conditional found in `before`, of which the branch
    /// this is the state of is read.
    pub(super) fn go_on_from(&mut self, before: &Self) {
        self.fewest_open = self.fewest_open.min(before.fewest_open);
    }

    pub(super) fn read(&mut self, code: &Code<'_>, at: usize) {
        self.closed = None;
        let follows_template = self.is_prefix && !self.last_is(code, b']');
        self.is_prefix = false;
        if at < self.read_until {
            self.last = Some(at);
            let first = code.text(self.statement.start);
            self.is_prefix = at + 1 == self.read_until && first == "template";
            return;
        }
        if self.is_boundary || follows_template {
            self.statement.start = at;
        }
        self.is_boundary = match code.token(at) {
            Some(Token::Word) => {
                self.word(code, at);
                false
            }
            Some(Token::Symbol(symbol)) => self.symbol(symbol, code, at),
            _ => false,
        };
        self.last = Some(at);
    }

    fn word(&mut self, code: &Code<'_>, at: usize) {
        let statement = &mut self.statement;
        match code.text(at) {
            "class" | "struct" | "union" if statement.body != Some(Around::Values) => {
                statement.body = Some(Around::Declarations);
                statement.is_type = true;
            }
            "enum" => {
                statement.body = Some(Around::Values);
                statement.is_type = true;
            }
            "namespace" => {
                statement.body = Some(Around::Declarations);
            }
            "extern" if code.token(at + 1) == Some(Token::Literal) => {
                statement.body = Some(Around::Declarations);
            }
            "template" if code.is_symbol(at + 1, b'<') => {
                self.read_until = code.after_template(at + 1).unwrap_or(at);
            }
            "operator" => self.read_until = after_operator(code, at),
            _ => {}
        }
    }

    /// Reads `symbol`, and gives whether a statement or a value may follow.
    fn symbol(&mut self, symbol: u8, code: &Code<'_>, at: usize) -> bool {
        match symbol {
            b'(' => {
                let holds = self.held_by_parentheses(code);
                self.statement.has_parameters |= holds == Around::Parameters;
                self.open(at, holds, true);
                false
            }
            b'[' => {
                // `if (ready) [[likely]]`
                let is_index = self.follows_value(code) && !code.is_symbol(at + 1, b'[');
                self.statement.is_lambda |= !is_index && starts_lambda(code, at);
                let holds = if is_index {
                    Around::Index
                } else {
                    Around::Arguments
                };
                self.open(at, holds, true);
                false
            }
            b'{' => {
                let (holds, goes_on) = self.held_by_braces(code);
                self.open(at, holds, goes_on);
                true
            }
            b')' => {
                self.close(false);
                false
            }
            b']' => {
                self.close(false);
                let start = self.statement.start;
                self.is_prefix = code.is_symbol(start, b'[')
                    && code.is_symbol(start + 1, b'[')
                    && code.after_group(start) == at + 1;
                false
            }
            b'}' => self.close(true),
            b';' => {
                self.statement = Statement::default();
                true
            }
            b',' => self.around() == Around::Values,
            b'=' => {
                self.statement.has_value = true;
                false
            }
            b'?' => {
                self.statement.questions += 1;
                false
            }
            b':' => self.colon(code),
            _ => false,
        }
    }

    /// Reads `:`, and gives whether it is that of a label: `public:`,
    /// `case Mode::On:`.
    fn colon(&mut self, code: &Code<'_>) -> bool {
        let statement = &mut self.statement;
        if statement.questions > 0 {
            statement.questions -= 1;
            return false;
        }
        let around = self
            .open
            .last()
            .map_or(Around::Declarations, |bracket| bracket.holds);
        if around == Around::Declarations && statement.has_parameters {
            statement.initializes = true;
            return false;
        }
        let first = code.text(statement.start);
        let is_label = self.last == Some(statement.start)
            || matches!(first, "case" | "public" | "private" | "protected");
        let ends = is_label
            && statement.body.is_none()
            && matches!(around, Around::Declarations | Around::Statements);
        if ends {
            self.statement = Statement::default();
        }
        ends
    }

    /// Opens the bracket that is the token `at`. `goes_on` tells whether the
    /// statement does after it is closed.
    fn open(&mut self, at: usize, holds: Around, goes_on: bool) {
        let mut statement = std::mem::take(&mut self.statement);
        if holds.is_in_braces() {
            statement.is_lambda = false;
        }
        self.open.push(Bracket {
            at,
            holds,
            statement: goes_on.then_some(statement),
        });
    }

    /// Closes a bracket, and gives whether its statement ends with it.
    fn close(&mut self, is_brace: bool) -> bool {
        // One of the other kind that is not closed is none of the code.
        let opened = if is_brace {
            let mut open = self.open.iter();
            open.rposition(|bracket| bracket.holds.is_in_braces())
        } else {
            let last = self.open.len().checked_sub(1);
            last.filter(|last| !self.open[*last].holds.is_in_braces())
        };
        let Some(opened) = opened else {
            self.fewest_open = self.fewest_open.min(self.open.len().saturating_sub(1));
            return is_brace;
        };
        let bracket = self.open[opened];
        self.open.truncate(opened);
        self.fewest_open = self.fewest_open.min(opened);
        self.closed = Some(bracket.holds);
        self.opened_at = bracket.at;
        self.statement = bracket.statement.unwrap_or_default();
        bracket.statement.is_none()
    }

    fn last_is(&self, code: &Code<'_>, byte: u8) -> bool {
        self.last.is_some_and(|last| code.is_symbol(last, byte))
    }

    /// Whether the last token read is a name, or ends the arguments of one.
    fn follows_name(&self, code: &Code<'_>) -> bool {
        let Some(last) = self.last else {
            return false;
        };
        match code.token(last) {
            Some(Token::Word) => !OPENS_STATEMENT.contains(&code.text(last)),
            Some(Token::Symbol(byte)) => byte == b'>' || byte == b']',
            _ => false,
        }
    }

    fn held_by_parentheses(&self, code: &Code<'_>) -> Around {
        let last = self.last.map_or("", |last| code.text(last));
        let is_first = !self.statement.has_parameters && !self.statement.has_value;
        match self.around() {
            Around::Declarations if is_first => {
                let is_operator = self.last.is_some_and(|last| last + 1 == self.read_until);
                let is_named = (last == ")" || self.follows_name(code))
                    && !TAKES_GROUP.contains(&last)
                    && !TYPE_WORDS.contains(&last);
                if is_operator || is_named {
                    Around::Parameters
                } else {
                    Around::Arguments
                }
            }
            Around::Parameters if last == ")" => Around::Parameters,
            _ => Around::Arguments,
        }
    }

    /// What the braces after what was read hold, and whether the statement
    /// goes on after them.
    fn held_by_braces(&self, code: &Code<'_>) -> (Around, bool) {
        let statement = &self.statement;
        if statement.is_lambda {
            return (Around::Statements, true);
        }
        if !self.is_in_block() || statement.has_value {
            return (Around::Values, true);
        }
        if let Some(body) = statement.body.filter(|_| !statement.has_parameters) {
            return (body, statement.is_type);
        }
        let is_code = if self.around() == Around::Declarations {
            // `int main(argc) int argc; { … }`, and `Repo() : size_{1} { … }`
            self.is_boundary
                || statement.has_parameters && !(statement.initializes && self.follows_name(code))
        } else {
            // `do {`, and not `Repo repo{1};`
            self.is_boundary || !self.follows_name(code)
        };
        if is_code {
            (Around::Statements, false)
        } else {
            (Around::Values, true)
        }
    }

    /// Whether the last token read ends a value, or a name.
    fn follows_value(&self, code: &Code<'_>) -> bool {
        self.last.is_some_and(|last| match code.token(last) {
            Some(Token::Word) => !matches!(
                code.text(last),
                "return" | "co_return" | "co_yield" | "delete" | "auto" | "case" | "else"
            ),
            Some(Token::Literal) => true,
            Some(Token::Symbol(byte)) => matches!(byte, b')' | b']' | b'>'),
            _ => false,
        })
    }

    /// Ends the statement being read, whose `;` is not in the text.
    pub(super) fn end_statement(&mut self) {
        self.statement = Statement::default();
        self.closed = None;
        self.is_boundary = true;
    }
}

/// Whether the `[` at token `at`, which follows no value, is that of a lambda,
/// and not of an attribute (`[[nodiscard]]`) or of a designator (`[FOO] = 1`).
fn starts_lambda(code: &Code<'_>, at: usize) -> bool {
    let after = code.token(code.after_group(at));
    !code.is_symbol(at + 1, b'[')
        && !matches!(after, Some(Token::Symbol(b'=' | b'.' | b'[' | b']')))
}

/// The token after the name of the operator whose word is the token `at`:
/// `operator()`, `operator new[]`, `operator const char *`.
pub(super) fn after_operator(code: &Code<'_>, at: usize) -> usize {
    let mut end = at + 1;
    let is_next_to = |at: usize| code.bytes(at - 1).end == code.bytes(at).start;
    match code.token(end) {
        Some(Token::Symbol(b'(' | b'[')) => end + 2,
        Some(Token::Symbol(_)) => {
            end += 1;
            let goes_on = |at| match code.token(at) {
                Some(Token::Symbol(byte)) => b"=<>&|+-*".contains(&byte) && is_next_to(at),
                _ => false,
            };
            while goes_on(end) {
                end += 1;
            }
            end
        }
        // `operator""_kg`
        Some(Token::Literal) => end + 1 + usize::from(code.token(end + 1) == Some(Token::Word)),
        _ => loop {
            match code.token(end) {
                Some(Token::Word | Token::Scope | Token::Symbol(b'*' | b'&' | b'[' | b']')) => {
                    end += 1;
                }
                Some(Token::Symbol(b'<')) => match code.after_template(end) {
                    Some(after) => end = after,
                    None => return end,
                },
                _ => return end,
            }
        },
    }
}
