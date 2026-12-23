//! Shared helpers used across the Rust language pipeline.

use std::cmp::Reverse;

use crate::models::ParsedEntity;

/// Find the index of the entity the given line belongs to.
///
/// Returns the innermost entity whose lines contain it: what follows a
/// `const`, `static` or `fn` declared in a function body belongs to the
/// function (issue #201). A line no entity contains goes to the one with the
/// largest `start_line` still before it, or, when none starts before it
/// (typical for file-level references like `use` statements that precede
/// every entity), to the first entity of the file.
///
/// The entities are NOT assumed to be sorted by `start_line`.
pub(crate) fn find_nearest_entity_by_line(entities: &[ParsedEntity], line: usize) -> usize {
    let before = || {
        entities
            .iter()
            .enumerate()
            .filter(|(_, entity)| entity.start_line <= line)
    };
    before()
        .filter(|(_, entity)| line <= entity.end_line)
        .max_by_key(|(_, entity)| (entity.start_line, Reverse(entity.end_line)))
        .or_else(|| before().max_by_key(|(_, entity)| entity.start_line))
        .or_else(|| {
            entities
                .iter()
                .enumerate()
                .min_by_key(|(_, entity)| entity.start_line)
        })
        .map_or(0, |(idx, _)| idx)
}
