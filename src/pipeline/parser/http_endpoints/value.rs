//! The strings of Java and Kotlin sources, as far as their file tells them.
//!
//! What a string is known to hold is kept apart from the names of what is not
//! known, for a text may hold what looks like one: the `<Canary.A>` of the
//! pattern `{sel: [<Canary.A>]+}` names no constant (issue #294). Both are only
//! together in the path of an endpoint and in the attributes of a client,
//! which are texts, until the other files are read ([`substitute_placeholders`]).

use serde::{Deserialize, Serialize};

use super::annotation::is_qualified_name;

/// A part of the value of a constant, or of an evaluated URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Piece {
    Text(String),
    /// An unknown part, named after its expression when it is a name.
    Hole(String),
    /// A name another file may declare a constant under.
    Constant(String),
}

impl Piece {
    /// How long it is in what [`written`] gives.
    pub(super) fn length(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Hole(name) | Self::Constant(name) => "<>".len() + name.len(),
        }
    }
}

/// `pieces` with the texts that follow one another in one.
pub(super) fn joined(pieces: impl IntoIterator<Item = Piece>) -> Vec<Piece> {
    let mut joined: Vec<Piece> = Vec::new();
    for piece in pieces {
        match (joined.last_mut(), piece) {
            (Some(Piece::Text(text)), Piece::Text(more)) => text.push_str(&more),
            (_, piece) => joined.push(piece),
        }
    }
    joined
}

/// `pieces` as one text, with what is not known as `<name>`:
/// `<Api.BASE>/items`.
pub(super) fn written(pieces: &[Piece]) -> String {
    let mut out = String::with_capacity(pieces.iter().map(Piece::length).sum());
    for piece in pieces {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Hole(name) | Piece::Constant(name) => out.extend(["<", name, ">"]),
        }
    }
    out
}

/// `text`, which [`written`] gave, with each constant of another file that it
/// names replaced with what `resolve` finds. A `<` that starts no name is one
/// of the text, as those of the groups of regular expressions:
/// `(?<number>[0-9]+)` (issue #288).
pub(super) fn substitute_placeholders(
    text: &str,
    mut resolve: impl FnMut(&str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (open, _) in text.match_indices('<') {
        if let Some((name, after)) = text[open + 1..].split_once('>')
            && is_qualified_name(name)
            && !text[..open].ends_with("(?")
            && let Some(value) = resolve(name)
        {
            out.extend([&text[copied..open], &value]);
            copied = text.len() - after.len();
        }
    }
    out + &text[copied..]
}

/// `value` with the properties of the configuration it is built from as
/// `<expression>`s: `<api.base>/items` for `${api.base}/items`.
pub(super) fn properties_as_unknown(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some((before, inner)) = rest.split_once("${")
        && let Some((property, after)) = inner.split_once('}')
    {
        out.extend([before, "<", property, ">"]);
        rest = after;
    }
    out + rest
}
