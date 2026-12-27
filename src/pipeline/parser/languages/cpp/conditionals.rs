//! The conditionals of the preprocessor the grammars cannot read.
//!
//! They read `#if … #else … #endif` between statements or declarations, each
//! branch being a sequence of them. C lets one be anywhere:
//!
//! ```c
//! #ifdef FAST
//!   if (is_fast(x)) {
//! #else
//!   if (x) {
//! #endif
//!     run();
//!   }
//! ```
//!
//! Both braces are then open for the grammar, and one is closed: the rest of
//! the file is an error. Such a conditional is read as its first branch, whose
//! code stays, without its directives. So does that of the other branches
//! that are sequences of statements.

use std::ops::Range;

use super::state::{Around, State};
use super::tokens::{Code, Directive, Token};

/// The words going on with the statement before them.
const CONTINUES: [&str; 2] = ["else", "catch"];

/// The conditionals of a text, and what to blank in it for the grammar to read
/// them.
pub(super) struct Conditionals<'a> {
    code: &'a Code<'a>,
    /// The first directive not read.
    next: usize,
    /// Those whose end is not read, the outermost first.
    open: Vec<Conditional>,
    pub blanked: Vec<Range<usize>>,
    /// The names in the directives among them, and the statements of the
    /// branches that are.
    pub unread: Vec<Range<usize>>,
    /// The other directives the grammar cannot read where they are, in the
    /// middle of a statement or of a list.
    pub misplaced: Vec<Range<usize>>,
}

/// A conditional whose end is not read.
struct Conditional {
    /// Its directives, by their places among those of the file.
    directives: Vec<usize>,
    /// What was read before it.
    before: State,
    /// Whether the grammar can read it as it is.
    is_readable: bool,
    /// The first branch, or the second one after `#if 0`, and what is read at
    /// its end.
    kept: Option<(usize, State)>,
    /// The other branches that are sequences of statements.
    complete: Vec<usize>,
}

impl<'a> Conditionals<'a> {
    pub(super) fn of(code: &'a Code<'a>) -> Self {
        Self {
            code,
            next: 0,
            open: Vec::new(),
            blanked: Vec::new(),
            unread: Vec::new(),
            misplaced: Vec::new(),
        }
    }

    /// Reads the directives before the token `at`, `state` being that of the
    /// code before them.
    pub(super) fn read_before(&mut self, at: usize, state: &mut State) {
        let next = self.code.text(at);
        while let Some((directive, bytes, before)) = self.code.directives.get(self.next)
            && *before <= at
        {
            let index = self.next;
            self.next += 1;
            match directive {
                Directive::If => {
                    let is_readable = state.is_boundary && state.is_in_block();
                    let start = state.branch();
                    self.open.push(Conditional {
                        directives: vec![index],
                        before: std::mem::replace(state, start),
                        is_readable: is_readable && !CONTINUES.contains(&next),
                        kept: None,
                        complete: Vec::new(),
                    });
                }
                Directive::Else => {
                    if let Some(conditional) = self.open.last_mut() {
                        let start = conditional.before.branch();
                        let end = std::mem::replace(state, start);
                        conditional.end_branch(end, index, next, self.code);
                    }
                }
                Directive::EndIf => {
                    if let Some(mut conditional) = self.open.pop() {
                        let end = std::mem::take(state);
                        conditional.end_branch(end, index, next, self.code);
                        *state = self.after(conditional);
                    }
                }
                Directive::Other => {
                    if !state.is_boundary || !state.is_in_block() {
                        self.misplaced.push(bytes.clone());
                    }
                }
            }
        }
    }

    /// The state after `conditional`, whose directives and whose branches that
    /// are not read are blanked if the grammar cannot read them.
    fn after(&mut self, conditional: Conditional) -> State {
        let before = conditional.before;
        if conditional.is_readable {
            return before;
        }
        let directives = conditional.directives.iter();
        let directives: Vec<_> = directives.map(|at| &self.code.directives[*at].1).collect();
        let (kept, mut state) = match conditional.kept {
            Some((kept, state)) => (Some(kept), state),
            None => (None, before.branch()),
        };
        for (branch, directive) in directives.iter().enumerate() {
            self.unread.extend(names_in(self.code.source, directive));
            let is_read =
                kept == Some(branch) || state.is_boundary && conditional.complete.contains(&branch);
            let end = match directives.get(branch + 1) {
                Some(next) if !is_read => next.start,
                _ => directive.end,
            };
            // Among declarations, what looks like a call declares a function.
            if !matches!(before.around(), Around::Declarations | Around::Parameters) {
                self.unread.push(directive.end..end);
            }
            self.blanked.push(directive.start..end);
        }
        state.go_on_from(&before);
        state
    }
}

impl Conditional {
    /// Ends the branch read, whose last state is `end`, at the directive
    /// `index`, `next` being the word after it.
    fn end_branch(&mut self, end: State, index: usize, next: &str, code: &Code<'_>) {
        let branch = self.directives.len() - 1;
        let is_complete = end.is_boundary && end.is_balanced_since(&self.before);
        self.is_readable &= is_complete && !CONTINUES.contains(&next);
        if self.kept.is_none() && !is_dead(code, self.directives[branch]) {
            self.kept = Some((branch, end));
        } else if is_complete {
            self.complete.push(branch);
        }
        self.directives.push(index);
    }
}

/// What is read along a text, the state `S`, through the conditionals in it:
/// each branch goes on from what precedes its conditional, and what follows
/// the conditional from the end of its first branch, or of the second one
/// after `#if 0`.
#[derive(Default)]
pub(super) struct Branches<S> {
    /// The first directive not read.
    next: usize,
    /// The branch read of each conditional whose end is not read, the outermost
    /// first.
    open: Vec<Branch<S>>,
}

struct Branch<S> {
    /// The directive it starts with, by its place among those of the file.
    directive: usize,
    /// What precedes its conditional.
    before: S,
    /// What the code after its conditional goes on from.
    kept: Option<S>,
}

impl<S: Copy> Branches<S> {
    /// Reads the directives before the token `at` of `code`, `state` being that
    /// of the code before them.
    pub(super) fn read_before(&mut self, at: usize, code: &Code<'_>, state: &mut S) {
        while let Some((directive, _, before)) = code.directives.get(self.next)
            && *before <= at
        {
            match directive {
                Directive::If => self.open.push(Branch {
                    directive: self.next,
                    before: *state,
                    kept: None,
                }),
                Directive::Else => {
                    if let Some(branch) = self.open.last_mut() {
                        branch.end(*state, code);
                        branch.directive = self.next;
                        *state = branch.before;
                    }
                }
                Directive::EndIf => {
                    if let Some(mut branch) = self.open.pop() {
                        branch.end(*state, code);
                        *state = branch.kept.unwrap_or(branch.before);
                    }
                }
                Directive::Other => {}
            }
            self.next += 1;
        }
    }
}

impl<S> Branch<S> {
    fn end(&mut self, state: S, code: &Code<'_>) {
        if self.kept.is_none() && !is_dead(code, self.directive) {
            self.kept = Some(state);
        }
    }
}

/// Whether the directive `at` is `#if 0`.
fn is_dead(code: &Code<'_>, at: usize) -> bool {
    let (directive, bytes, _) = &code.directives[at];
    let condition = code.source[bytes.clone()].split_once("if");
    *directive == Directive::If && condition.is_some_and(|(_, rest)| rest.trim() == "0")
}

/// The names in the directive at `bytes`, its own first word aside.
fn names_in(source: &str, bytes: &Range<usize>) -> Vec<Range<usize>> {
    let directive = source[bytes.clone()].trim_start_matches('#');
    let code = Code::of(directive);
    let start = bytes.end - directive.len();
    let words = code
        .tokens
        .iter()
        .filter(|(token, _)| *token == Token::Word);
    words
        .skip(1)
        .map(|(_, bytes)| start + bytes.start..start + bytes.end)
        .collect()
}
