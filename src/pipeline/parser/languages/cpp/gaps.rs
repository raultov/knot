//! What C and C++ have, macros aside, that their grammars cannot read:
//! `int x __attribute__((unused)) = 3;`, `size_t : 4;`, `this->operator()(x)`.

use std::ops::Range;

use super::arguments::arguments;
use super::macros::{Change, is_macro_name, is_name, leave_out};
use super::state::{Around, State, after_operator};
use super::tokens::{Code, TYPE_WORDS, Token};

/// The words before the attributes of GCC.
const ATTRIBUTES: [&str; 2] = ["__attribute", "__attribute__"];

/// The words between `asm` and its `(`.
const AFTER_ASM: [&str; 7] = [
    "__inline",
    "__inline__",
    "__volatile",
    "__volatile__",
    "goto",
    "inline",
    "volatile",
];

/// The words that `:` follows and that are no label.
const NO_LABELS: [&str; 4] = ["default", "public", "private", "protected"];

/// The words before a condition.
pub(super) const TAKES_CONDITION: [&str; 3] = ["if", "switch", "while"];

/// How many tokens the declarations of the parameters of a function are read
/// for, at most.
const MAX_DECLARED: usize = 256;

/// What to change for the grammar to read the code at token `at`.
pub(super) fn changes_at(code: &Code<'_>, at: usize, state: &State) -> Vec<Change> {
    let gap = Gap { code, state, at };
    match code.token(at) {
        Some(Token::Word) if code.text(at) == "new" => gap.type_created(),
        Some(Token::Word) => gap.at_word().into_iter().collect(),
        Some(Token::Symbol(symbol)) => gap.at_symbol(symbol).into_iter().collect(),
        _ => Vec::new(),
    }
}

struct Gap<'a> {
    code: &'a Code<'a>,
    state: &'a State,
    at: usize,
}

impl Gap<'_> {
    /// Whether the token `at` is the symbol `byte` with nothing after it.
    fn is_next_to(&self, at: usize, byte: u8) -> bool {
        let code = self.code;
        code.is_symbol(at + 1, byte) && code.bytes(at).end == code.bytes(at + 1).start
    }

    /// Whether the last token read may be the name something is declared with.
    fn follows_name(&self) -> bool {
        self.state.last.is_some_and(|last| is_name(self.code, last))
    }

    /// `main(argc, argv) char **argv; { … }`: a function of C whose type is
    /// not written, which is `int`.
    fn untyped_function(&self) -> Option<Change> {
        let (code, state, at) = (self.code, self.state, self.at);
        let start = state.start_of_statement();
        let follows_storage = || at == start + 1 && matches!(code.text(start), "static" | "extern");
        let is_first = state.starts_statement() || follows_storage();
        if code.is_cpp
            || !is_first
            || state.around() != Around::Declarations
            || !is_name(code, at)
            || is_macro_name(code.text(at))
        {
            return None;
        }
        let after = code.after_arguments(at + 1);
        let end = if after == at + 1 {
            return None;
        } else {
            self.after_declared_parameters(after)?
        };
        Some(Change::Untyped {
            tokens: at + 1..end,
            declared: after..end,
        })
    }

    /// The `{` at token `at`, or after the declarations of parameters there.
    fn after_declared_parameters(&self, at: usize) -> Option<usize> {
        let code = self.code;
        let mut end = at;
        while !code.is_symbol(end, b'{') {
            let is_declaration = match code.token(end)? {
                Token::Word | Token::Literal => true,
                Token::Symbol(symbol) => matches!(symbol, b'*' | b',' | b';' | b'[' | b']'),
                Token::Scope => false,
            };
            if !is_declaration || end - at > MAX_DECLARED {
                return None;
            }
            end += 1;
        }
        (end == at || code.is_symbol(end - 1, b';')).then_some(end)
    }

    fn at_word(&self) -> Option<Change> {
        if let Some(untyped) = self.untyped_function() {
            return Some(untyped);
        }
        let (code, state, at) = (self.code, self.state, self.at);
        let text = code.text(at);
        let last = state.last.map_or("", |last| code.text(last));
        let after = code.after_arguments(at + 1);
        let is_left_out = match text {
            // `run(typename T::value_type())`
            "typename" => {
                let is_value = matches!(
                    state.around(),
                    Around::Arguments | Around::Index | Around::Values
                );
                return (is_value && last != "<").then(|| leave_out(at..at + 1));
            }
            // `extern int __cdecl abs(int a);`
            "__cdecl" | "__fastcall" | "__stdcall" | "__thiscall" | "__vectorcall" => {
                return Some(leave_out(at..at + 1));
            }
            "unsigned" | "signed" | "long" | "short" => return self.number_made(last),
            "_asm" | "asm" | "__asm" | "__asm__" => {
                return self
                    .assembly_of_microsoft()
                    .or_else(|| self.operands_of_assembly());
            }
            "static_assert" => return self.message_of_assertion(after),
            // `try { … } CATCH(...) { … }`
            "try" if code.is_symbol(at + 1, b'{') => {
                let end = code.after_group(at + 1);
                end > at + 2 && code.token(end) == Some(Token::Word) && code.text(end) != "catch"
            }
            "template" | "extern" if state.starts_statement() => return self.instantiation(),
            // `if CONSTEXPR (size > 1) {`
            _ if TAKES_CONDITION.contains(&last) && is_macro_name(text) => {
                return code.is_symbol(at + 1, b'(').then(|| leave_out(at..at + 1));
            }
            // `__declspec(allocate(".data"))`
            "__declspec" => after > at + 4,
            "decltype" => return self.type_of_expression(after),
            // `__attribute__((fallthrough));`
            _ if ATTRIBUTES.contains(&text) && state.around() == Around::Statements => {
                state.starts_statement() && code.is_symbol(after, b';')
                    || self.is_misplaced(last, after)
            }
            // `typedef void (Repo::*Run)() const;`
            "const" => last == ")" && state.is_in_typedef(code) && code.is_symbol(at + 1, b';'),
            "operator" => return self.operator_called(last),
            "offsetof" => return self.path_of_offset(),
            _ if ATTRIBUTES.contains(&text) => self.is_misplaced(last, after),
            _ if last == "[" => {
                // `int values[static 4]`, whose word may be a macro.
                let is_first = !matches!(code.token(at + 1), Some(Token::Symbol(_)) | None);
                is_first && (text == "static" || is_macro_name(text))
            }
            _ if self.labels_nothing() => return Some(leave_out(at..at + 2)),
            // `using Same DEPRECATED("…") = Repo;`
            _ if state.last == Some(state.start_of_statement() + 1)
                && code.text(state.start_of_statement()) == "using"
                && is_macro_name(text) =>
            {
                code.is_symbol(after, b'=')
            }
            // `enum { FIELD(size, 0, 6), FIELD(kind) = 2, LAST }`
            _ if state.is_in_enum() && matches!(last, "{" | ",") && after > at + 1 => {
                let has_value = code.is_symbol(after, b'=');
                let start = at + usize::from(has_value);
                let end = after + usize::from(code.is_symbol(after, b','));
                return is_name(code, at).then(|| leave_out(start..end));
            }
            _ => {
                // `Repo::` in `void (Repo::*run)(int)`
                let end = code.after_path(at + 1);
                let is_member = is_name(code, at)
                    && last != "::"
                    && code.token(end - 1) == Some(Token::Scope)
                    && code.is_symbol(end, b'*');
                return is_member.then(|| leave_out(at..end));
            }
        };
        is_left_out.then(|| leave_out(at..after))
    }

    /// Whether the label here, `out:`, is before no statement: the grammars do
    /// not read it before a directive nor at the end of a block.
    fn labels_nothing(&self) -> bool {
        let (code, state) = (self.code, self.state);
        let is_label = |at: usize| {
            is_name(code, at) && !NO_LABELS.contains(&code.text(at)) && code.is_symbol(at + 1, b':')
        };
        if !state.starts_statement() || state.around() != Around::Statements {
            return false;
        }
        let mut end = self.at;
        while is_label(end) {
            end += 2;
        }
        end > self.at && (code.is_symbol(end, b'}') || code.has_directive_before(end))
    }

    /// Whether the attributes here, which end before the token `after`, are
    /// where the grammars know none: after the name of a variable or of a
    /// value, and before that of a `typedef`.
    fn is_misplaced(&self, last: &str, after: usize) -> bool {
        let (code, state) = (self.code, self.state);
        if state.is_in_typedef(code) {
            return last != "}" && !code.is_symbol(after, b';');
        }
        let is_variable = match state.around() {
            Around::Values => true,
            Around::Declarations => !state.is_in_class(),
            around => around == Around::Statements,
        };
        let is_start = state.last == Some(state.start_of_statement());
        is_variable
            && self.follows_name()
            && (!is_start || state.around() == Around::Values)
            && matches!(
                code.token(after),
                Some(Token::Symbol(b';' | b'=' | b',' | b'{' | b'}'))
            )
    }

    /// The `decltype` of `decltype(values)().swap(values);`, or all but the
    /// last of the expressions in `decltype(run(), size())`.
    fn type_of_expression(&self, after: usize) -> Option<Change> {
        let (code, at) = (self.code, self.at);
        if code.is_symbol(after, b'(') && !code.is_symbol(after + 1, b'*') {
            return Some(leave_out(at..at + 1));
        }
        let end = after.checked_sub(1).filter(|end| *end > at + 2)?;
        let last = arguments(code, at + 2..end).pop()?;
        (last.start > at + 2).then(|| leave_out(at + 2..last.start))
    }

    /// `template class API Stack<int>;`, and the `extern` of `extern template
    /// void run<int>();`.
    fn instantiation(&self) -> Option<Change> {
        let (code, at) = (self.code, self.at);
        let start = at + usize::from(code.text(at) == "extern");
        if code.text(start) != "template" || code.is_symbol(start + 1, b'<') {
            return None;
        }
        if !matches!(code.text(start + 1), "class" | "struct" | "union") {
            return (start > at).then(|| leave_out(at..start));
        }
        let mut end = start + 1;
        while matches!(code.token(end), Some(Token::Word | Token::Scope)) {
            end = code.after_arguments(code.after_path(end + 1));
        }
        code.is_symbol(end, b';').then(|| leave_out(at..end))
    }

    /// `, MESSAGE` in `static_assert(size > 1, MESSAGE)`, whose arguments end
    /// before the token `after`: the grammar knows no message but a string.
    fn message_of_assertion(&self, after: usize) -> Option<Change> {
        let (code, start) = (self.code, self.at + 2);
        let end = after.checked_sub(1).filter(|end| *end > start)?;
        let condition = arguments(code, start..end).into_iter().next()?;
        let has_string = (condition.end..end).any(|at| code.text(at).ends_with('"'));
        (condition.end < end && !has_string).then(|| leave_out(condition.end..end))
    }

    /// `this->operator()(x)`, whose name is read as one word.
    fn operator_called(&self, last: &str) -> Option<Change> {
        let (code, at) = (self.code, self.at);
        let is_arrow = last == ">" && self.at >= 2 && code.is_symbol(at - 2, b'-');
        let end = after_operator(code, at);
        let is_sign = matches!(code.token(at + 1), Some(Token::Symbol(_)));
        let is_called = (is_arrow || last == ".") && is_sign && code.is_symbol(end, b'(');
        is_called.then_some(Change::Write {
            tokens: at + 1..end,
            byte: b'_',
        })
    }

    /// `.size` in `offsetof(point, first.size)`.
    fn path_of_offset(&self) -> Option<Change> {
        let (code, at) = (self.code, self.at);
        let end = code.after_arguments(at + 1);
        let is_path = |at: &usize| matches!(code.token(*at), Some(Token::Symbol(b'.' | b'[')));
        let comma = (at..end).rfind(|at| code.is_symbol(*at, b','))?;
        let start = (comma..end).find(is_path)?;
        Some(leave_out(start..end - 1))
    }

    /// `const` and `*` in `new const char *[4]`.
    fn type_created(&self) -> Vec<Change> {
        let code = self.code;
        let mut start = self.at + 1;
        while code.text(start) == "const" {
            start += 1;
        }
        let mut end = start;
        while TYPE_WORDS.contains(&code.text(end)) {
            end += 1;
        }
        if is_name(code, end) {
            end = code.after_path(end + 1);
        }
        let mut after = end;
        while code.is_symbol(after, b'*') || code.text(after) == "const" {
            after += 1;
        }
        let pointers = if code.is_symbol(after, b'[') {
            end..after
        } else {
            end..end
        };
        let left_out = [self.at + 1..start, pointers].into_iter();
        left_out
            .filter(|tokens| !tokens.is_empty())
            .map(leave_out)
            .collect()
    }

    fn at_symbol(&self, symbol: u8) -> Option<Change> {
        let (code, state, at) = (self.code, self.state, self.at);
        let left_out = match symbol {
            // `void run() { {} }`, which the grammar of C++ takes for a value.
            b'{' if code.is_cpp
                && state.around() == Around::Statements
                && state.last.is_some_and(|last| code.is_symbol(last, b'{'))
                && code.is_symbol(at + 1, b'}')
                && code.is_symbol(at + 2, b'}') =>
            {
                return Some(self.empty_statement(at + 2));
            }
            // `object->*method`, which then reads as a product.
            b'-' if self.is_next_to(at, b'>') && self.is_next_to(at + 1, b'*') => at..at + 2,
            b'.' if self.is_next_to(at, b'*') => at..at + 1,
            // `{.first{1}}`
            b'.' if state.around() == Around::Values
                && code.token(at + 1) == Some(Token::Word)
                && code.is_symbol(at + 2, b'{') =>
            {
                at..at + 2
            }
            // `enum : uint8_t { A }`
            b':' if state.last.is_some_and(|last| code.text(last) == "enum") => {
                at..self.start_of_body()?
            }
            b'*' if state.around() == Around::Parameters => self.unnamed_pointer()?,
            b':' if state.is_in_class() => self.size_of_field()?,
            // `[[nodiscard]] friend bool same(const Repo &a, const Repo &b);`
            b'[' if state.is_in_class() && code.text(code.after_group(at)) == "friend" => {
                at..code.after_group(at)
            }
            // `enum { A [[deprecated]] = 1 }`
            b'[' if state.around() == Around::Values
                && code.is_symbol(at + 1, b'[')
                && self.follows_name() =>
            {
                at..code.after_group(at)
            }
            // `void (^)(int)`, a block of Apple.
            b'^' if state.last.is_some_and(|last| code.is_symbol(last, b'(')) => {
                return Some(self.written(b'*'));
            }
            // `void run(Options options = {})`
            b'=' if state.around() == Around::Parameters && code.is_symbol(at + 1, b'{') => {
                at..code.after_group(at + 1)
            }
            b'=' if self.has_no_body() => at..at + 2,
            b'=' if self.is_in_sequence() => return Some(self.written(b'+')),
            // `enable_if_t<size >= 2>`
            b'>' if self.is_next_to(at, b'=')
                && matches!(code.token(at + 2), Some(Token::Literal | Token::Word))
                && code.is_symbol(at + 3, b'>') =>
            {
                return Some(self.written(b'='));
            }
            _ => return None,
        };
        Some(leave_out(left_out))
    }

    /// The token of the `{` after the type an `enum` has its values of.
    fn start_of_body(&self) -> Option<usize> {
        let code = self.code;
        let mut end = self.at + 1;
        while matches!(code.token(end), Some(Token::Word | Token::Scope)) {
            end += 1;
        }
        code.is_symbol(end, b'{').then_some(end)
    }

    /// Whether the `=` here is that of `= delete;` where the grammar knows
    /// none: after a conversion operator, or after a function of no class that
    /// is no other operator nor a constructor.
    fn has_no_body(&self) -> bool {
        let (code, state, at) = (self.code, self.state, self.at);
        if code.text(at + 1) != "delete" || !code.is_symbol(at + 2, b';') {
            return false;
        }
        let operator = (state.start_of_statement()..at).find(|at| code.text(*at) == "operator");
        match operator.map(|at| code.token(at + 1)) {
            Some(Some(Token::Word | Token::Scope)) => true,
            Some(_) => false,
            None => !state.is_in_class() && !self.is_after_constructor(),
        }
    }

    /// Whether the declaration here is that of `Repo::Repo(…)` or of
    /// `Repo::~Repo()`.
    fn is_after_constructor(&self) -> bool {
        let (code, start) = (self.code, self.state.start_of_statement());
        let is_path = |at: usize| code.token(at) == Some(Token::Scope);
        let is_same = |at: usize| code.text(at - 1) == code.text(at + 1);
        (start + 1..self.at)
            .filter(|at| is_path(*at))
            .any(|at| code.is_symbol(at + 1, b'~') || is_same(at) && code.is_symbol(at + 2, b'('))
    }

    /// `unsigned` in `(unsigned(size) << 2)`, which the grammar takes for a
    /// type. That of `unsigned()` is a number.
    fn number_made(&self, last: &str) -> Option<Change> {
        let (code, state, at) = (self.code, self.state, self.at);
        let is_value = last == "return"
            || state.last.is_some_and(|last| match code.token(last) {
                Some(Token::Symbol(byte)) => !matches!(byte, b';' | b'{' | b'}' | b'>'),
                _ => false,
            });
        let is_call = code.is_cpp && code.is_symbol(at + 1, b'(');
        if !is_call || !is_value || state.around() == Around::Parameters {
            return None;
        }
        Some(if code.is_symbol(at + 2, b')') {
            Change::Write {
                tokens: at..at + 3,
                byte: b'0',
            }
        } else {
            leave_out(at..at + 1)
        })
    }

    /// `__asm { mov eax, 1 }`, and `__asm mov eax, 1` to the end of its line,
    /// as a statement of no effect.
    fn assembly_of_microsoft(&self) -> Option<Change> {
        let (code, start) = (self.code, self.at + 1);
        if self.state.around() != Around::Statements {
            return None;
        }
        if code.is_symbol(start, b'{') {
            let end = code.after_group(start);
            return (end > start).then(|| self.empty_statement(end));
        }
        if code.token(start) != Some(Token::Word) || AFTER_ASM.contains(&code.text(start)) {
            return None;
        }
        let mut end = start + 1;
        while code
            .token(end)
            .is_some_and(|token| token != Token::Symbol(b'}'))
            && !code.starts_line(end)
        {
            end += 1;
        }
        Some(self.empty_statement(end))
    }

    /// `;` in place of what is before the token `end`.
    fn empty_statement(&self, end: usize) -> Change {
        Change::Write {
            tokens: self.at..end,
            byte: b';',
        }
    }

    /// The operands of some assembly when one is a macro:
    /// `asm("ld %0" : POINTER(path))`.
    fn operands_of_assembly(&self) -> Option<Change> {
        let code = self.code;
        let mut open = self.at + 1;
        while code.token(open) == Some(Token::Word) {
            open += 1;
        }
        let end = code
            .after_arguments(open)
            .checked_sub(1)
            .filter(|end| *end > open)?;
        let starts = |at: &usize| {
            matches!(
                code.token(at - 1),
                Some(Token::Symbol(b':' | b',') | Token::Scope)
            )
        };
        let mut at = open + 1;
        let mut first = None;
        let mut has_macro = false;
        while at < end {
            if code.is_symbol(at, b':') || code.token(at) == Some(Token::Scope) {
                first.get_or_insert(at);
            }
            has_macro |= first.is_some() && starts(&at) && code.token(at) == Some(Token::Word);
            at = code.after_group(at).max(at + 1);
        }
        first
            .filter(|_| has_macro)
            .map(|first| leave_out(first..end))
    }

    fn written(&self, byte: u8) -> Change {
        Change::Write {
            tokens: self.at..self.at + 1,
            byte,
        }
    }

    /// The `*` of `char * = 0` and of `Args *... args`.
    fn unnamed_pointer(&self) -> Option<Range<usize>> {
        let (code, at) = (self.code, self.at);
        let mut end = at;
        while code.is_symbol(end, b'*') {
            end += 1;
        }
        let is_default = code.is_symbol(end, b'=') && !code.is_symbol(end + 1, b'=');
        let is_pack = code.is_symbol(end, b'.') && code.is_symbol(end + 1, b'.');
        (is_default || is_pack).then_some(at..end)
    }

    /// `: 2` in `int mode : 2 {1};`.
    fn size_of_field(&self) -> Option<Range<usize>> {
        let (code, at) = (self.code, self.at);
        let is_first = matches!(code.token(at + 1), Some(Token::Literal | Token::Word));
        let has_value = matches!(code.token(at + 2), Some(Token::Symbol(b'{' | b'=')));
        let is_field = self.state.is_field() && self.follows_name();
        (is_first && has_value && is_field).then_some(at..at + 2)
    }

    /// Whether the `=` here gives a value to the first expression of
    /// `(size = read(), size > 0)`, which the grammar of C++ takes for the
    /// folding of a pack.
    fn is_in_sequence(&self) -> bool {
        let (code, at) = (self.code, self.at);
        let is_part = code.is_symbol(at + 1, b'=')
            || at.checked_sub(1).is_some_and(|before| {
                matches!(
                    code.token(before),
                    Some(Token::Symbol(b'=' | b'!' | b'<' | b'>'))
                )
            });
        let Some(open) = self.state.opened().filter(|_| code.is_cpp && !is_part) else {
            return false;
        };
        let is_expression = open
            .checked_sub(1)
            .is_some_and(|before| match code.token(before) {
                Some(Token::Symbol(byte)) => !matches!(byte, b')' | b']' | b'>'),
                Some(Token::Word) => code.text(before) == "return",
                _ => false,
            });
        if !is_expression || !code.is_symbol(open, b'(') {
            return false;
        }
        let end = code.after_group(open);
        let mut at = open + 1;
        while at + 1 < end {
            if code.is_symbol(at, b',') {
                return at > self.at;
            }
            at = code.after_group(at).max(at + 1);
        }
        false
    }
}
