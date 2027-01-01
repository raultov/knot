use super::declared_types::DeclaredTypes;
use super::extractor::FileContext;
use super::languages::{cpp, csharp, java, javascript, kotlin, python, typescript};
use crate::models::{EntityKind, ParsedEntity, ReferenceIntent};
use std::collections::{BTreeSet, HashSet};
use tree_sitter::Node;

/// The name of the entity standing for a file as a whole.
const MODULE: &str = "<module>";

/// The bytes of a file whose references its entities already carry.
#[derive(Debug, Default)]
pub(crate) struct Covered {
    /// Those of every entity, which records the types it names.
    entities: Vec<(usize, usize)>,
    /// Those of the entities recording the calls they make: not a class,
    /// whose field initializers and static blocks make some.
    calls: Vec<(usize, usize)>,
}

impl Covered {
    pub(crate) fn add(&mut self, entity: Option<Node<'_>>, calls_of: Option<Node<'_>>) {
        let range = |node: Node<'_>| (node.start_byte(), node.end_byte());
        self.entities.extend(entity.map(range));
        self.calls.extend(calls_of.map(range));
    }
}

/// `ranges` joined where they overlap, in order: a file may hold thousands.
fn merged(ranges: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut ranges = ranges.to_vec();
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        match merged.last_mut() {
            Some((_, last)) if start <= *last => *last = end.max(*last),
            _ => merged.push((start, end)),
        }
    }
    merged
}

/// Whether byte `at` is in one of the `merged` ranges.
fn holds(merged: &[(usize, usize)], at: usize) -> bool {
    let started = merged.partition_point(|(start, _)| *start <= at);
    started > 0 && at < merged[started - 1].1
}

/// Third pass: give the references made outside the entities recording their
/// own to the innermost entity around them: the calls of a field initializer
/// to the class or the field, those of a statement of the file to a synthetic
/// `<module>` entity.
pub(crate) fn collect_orphaned_references(
    root: Node<'_>,
    file: &FileContext<'_>,
    entities: &mut Vec<ParsedEntity>,
    covered: &Covered,
) {
    let FileContext {
        source,
        lang_name,
        file_path,
        repo_name,
        types,
        hidden,
        ..
    } = file;
    let mut intents: Vec<(ReferenceIntent, usize)> = Vec::new();
    collect_all_reference_intents_with_byte_pos(root, source, lang_name, types, &mut intents);

    let (of_entities, of_calls) = (merged(&covered.entities), merged(&covered.calls));
    intents.retain(|(intent, at)| {
        let covered = match intent {
            ReferenceIntent::TypeReference { .. } | ReferenceIntent::PatternReference { .. } => {
                &of_entities
            }
            _ => &of_calls,
        };
        !holds(covered, *at)
    });
    // The annotations of an expression, and the macros on no declaration, are
    // in no tree.
    if !hidden.is_empty() {
        let starts: HashSet<usize> = covered.entities.iter().map(|(start, _)| *start).collect();
        let of_expressions = hidden.iter().filter(|(target, _)| !starts.contains(target));
        let annotations = of_expressions.flat_map(|(_, annotations)| annotations);
        intents.extend(annotations.flat_map(|annotation| annotation.references.clone()));
    }
    if intents.is_empty() {
        return;
    }

    // Around every line: the entities of the file are around fewer.
    entities.push(module_entity(lang_name, file_path, repo_name));
    let lines: Vec<usize> = intents.iter().map(|(intent, _)| intent.line()).collect();
    let owners = innermost_entities(entities, &lines);
    for ((intent, _), owner) in intents.into_iter().zip(owners) {
        entities[owner].reference_intents.push(intent);
    }
    entities.pop_if(|module| module.reference_intents.is_empty());
}

/// The index of the entity [`find_nearest_entity_by_line`] finds around each
/// of `lines`, one of `entities` being around all of them. The lines are read
/// in order, so that neither a file of thousands of entities nor one of
/// thousands of calls is read once for each.
fn innermost_entities(entities: &[ParsedEntity], lines: &[usize]) -> Vec<usize> {
    let mut by_start: Vec<usize> = (0..entities.len()).collect();
    by_start.sort_by_key(|&index| entities[index].start_line);
    let mut by_start = by_start.into_iter().peekable();
    let mut in_order: Vec<usize> = (0..lines.len()).collect();
    in_order.sort_by_key(|&asked| lines[asked]);

    let mut found = vec![0; lines.len()];
    // Those started, the one spanning the fewest lines first.
    let mut started: BTreeSet<(usize, usize)> = BTreeSet::new();
    for asked in in_order {
        let line = lines[asked];
        while let Some(index) = by_start.next_if(|&index| entities[index].start_line <= line) {
            let entity = &entities[index];
            let span = entity.end_line.saturating_sub(entity.start_line);
            started.insert((span, index));
        }
        while let Some(&(span, index)) = started.first() {
            if entities[index].end_line >= line {
                found[asked] = index;
                break;
            }
            started.remove(&(span, index));
        }
    }
    found
}

/// Whether `entity` is the synthetic one standing for a file as a whole.
pub(crate) fn is_module_entity(entity: &ParsedEntity) -> bool {
    entity.name == MODULE
}

/// The first of the `entities` of `file_path`, which holds what is recorded
/// for the file as a whole: a synthetic `<module>` one when the file declares
/// none (nothing but `#include`s, or empty `impl` blocks).
pub(crate) fn first_entity<'a>(
    entities: &'a mut Vec<ParsedEntity>,
    lang_name: &str,
    file_path: &str,
    repo_name: &str,
) -> &'a mut ParsedEntity {
    if entities.is_empty() {
        entities.push(module_entity(lang_name, file_path, repo_name));
    }
    &mut entities[0]
}

/// The synthetic `<module>` entity of a file, added when it has none.
pub(crate) fn module_of<'a>(
    entities: &'a mut Vec<ParsedEntity>,
    lang_name: &str,
    file_path: &str,
    repo_name: &str,
) -> &'a mut ParsedEntity {
    let known = entities.iter().position(|entity| entity.name == MODULE);
    let index = known.unwrap_or_else(|| {
        entities.push(module_entity(lang_name, file_path, repo_name));
        entities.len() - 1
    });
    &mut entities[index]
}

/// Makes the `<module>` entity of a file of `lines` lines, around every line
/// while it is parsed, end where the file does.
pub(crate) fn end_with_file(entities: &mut [ParsedEntity], lines: usize) {
    let unended = entities.iter_mut().filter(|e| e.end_line == usize::MAX);
    unended.for_each(|entity| entity.end_line = lines.max(entity.start_line));
}

/// A synthetic `<module>` entity spanning the whole of `file_path`.
pub(crate) fn module_entity(lang_name: &str, file_path: &str, repo_name: &str) -> ParsedEntity {
    let module_kind = match lang_name {
        "python" => EntityKind::PythonModule,
        "rust" => EntityKind::RustModule,
        // C# top-level statements (C# 9 Program.cs with no class) live in a
        // file-scoped, namespace-less context — surface the synthetic module
        // as a namespace.
        "csharp" => EntityKind::CSharpNamespace,
        _ => EntityKind::Function,
    };
    ParsedEntity::new(
        MODULE,
        module_kind,
        MODULE,
        None,
        None,
        lang_name,
        file_path,
        1,
        usize::MAX,
        None,
        repo_name,
    )
}

/// Collect ALL call/new/jsx intents from the entire AST, paired with byte position.
pub(crate) fn collect_all_reference_intents_with_byte_pos(
    node: Node<'_>,
    source: &[u8],
    lang_name: &str,
    types: &DeclaredTypes,
    intents: &mut Vec<(ReferenceIntent, usize)>,
) {
    if lang_name == "typescript" {
        typescript::collect_all_reference_intents_typescript(node, source, types, intents);
    } else if lang_name == "java" {
        java::collect_all_reference_intents_java(node, source, types, intents);
    } else if lang_name == "javascript" {
        javascript::collect_all_reference_intents_javascript(node, source, types, intents);
    } else if lang_name == "python" {
        python::collect_all_reference_intents_python(node, source, types, intents);
    } else if matches!(lang_name, "c" | "cpp" | "objc" | "objcpp") {
        cpp::collect_all_references_cpp(node, source, lang_name, types, intents);
    } else if lang_name == "kotlin" {
        // collect_all_reference_intents_kotlin emits each intent with its correct byte_pos,
        // ensuring calls inside method bodies fall within covered ranges and are NOT orphaned.
        kotlin::collect_all_reference_intents_kotlin(node, source, types, intents);
    } else if lang_name == "csharp" {
        // collect_all_reference_intents_csharp emits each intent with its
        // correct byte_pos (the Kotlin approach), so calls inside method
        // bodies fall within covered ranges and are NOT orphaned. Top-level
        // statements, usings, and attributes outside entity ranges survive.
        csharp::collect_all_reference_intents_csharp(node, source, types, intents);
    }
}

/// Find the entity index nearest to the given line number.
/// First pass: tries to find an entity that CONTAINS the target line (start_line <= target_line <= end_line).
/// Second pass: falls back to the closest entity at or before target_line.
/// Third pass: falls back to the closest entity overall.
pub(crate) fn find_nearest_entity_by_line(entities: &[ParsedEntity], target_line: usize) -> usize {
    let mut best_idx = 0;
    let mut best_distance = usize::MAX;

    // First pass: find entity that contains the target line (start_line <= target_line <= end_line)
    for (idx, entity) in entities.iter().enumerate() {
        if target_line >= entity.start_line && target_line <= entity.end_line {
            // Prefer the entity with smallest range that contains the target
            let range_size = entity.end_line - entity.start_line;
            if range_size < best_distance {
                best_distance = range_size;
                best_idx = idx;
            }
        }
    }

    // If no entity contains the target, second pass: find closest entity at or before target_line
    if best_distance == usize::MAX {
        for (idx, entity) in entities.iter().enumerate() {
            let entity_line = entity.start_line;
            if entity_line <= target_line {
                let distance = target_line - entity_line;
                if distance < best_distance {
                    best_distance = distance;
                    best_idx = idx;
                }
            }
        }
    }

    // If still no match, third pass: fall back to closest entity overall
    if best_distance == usize::MAX {
        for (idx, entity) in entities.iter().enumerate() {
            let distance = entity.start_line.abs_diff(target_line);
            if distance < best_distance {
                best_distance = distance;
                best_idx = idx;
            }
        }
    }

    best_idx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ParsedEntity;

    #[test]
    fn test_find_nearest_entity_by_line_before() {
        // Create mock entities at specific lines
        let entity1 = ParsedEntity::new(
            "Entity1",
            EntityKind::Class,
            "Entity1",
            None,
            None,
            "java",
            "/test.java",
            10,
            20,
            None,
            "test-repo",
        );
        let entity2 = ParsedEntity::new(
            "Entity2",
            EntityKind::Method,
            "Entity2",
            None,
            None,
            "java",
            "/test.java",
            30,
            40,
            None,
            "test-repo",
        );
        let entity3 = ParsedEntity::new(
            "Entity3",
            EntityKind::Function,
            "Entity3",
            None,
            None,
            "java",
            "/test.java",
            50,
            60,
            None,
            "test-repo",
        );

        let entities = vec![entity1, entity2, entity3];

        // Target line 25 should be assigned to entity1 (at line 10, since 25 > 10 and closest entity before it)
        let idx = find_nearest_entity_by_line(&entities, 25);
        assert_eq!(idx, 0, "Line 25 should be assigned to entity1 (line 10)");
    }

    #[test]
    fn test_find_nearest_entity_by_line_exact() {
        let entity1 = ParsedEntity::new(
            "Entity1",
            EntityKind::Class,
            "Entity1",
            None,
            None,
            "java",
            "/test.java",
            10,
            20,
            None,
            "test-repo",
        );

        let entities = vec![entity1];

        let idx = find_nearest_entity_by_line(&entities, 10);
        assert_eq!(idx, 0);
    }

    #[test]
    fn test_find_nearest_entity_by_line_after() {
        let entity1 = ParsedEntity::new(
            "Entity1",
            EntityKind::Class,
            "Entity1",
            None,
            None,
            "java",
            "/test.java",
            10,
            20,
            None,
            "test-repo",
        );
        let entity2 = ParsedEntity::new(
            "Entity2",
            EntityKind::Method,
            "Entity2",
            None,
            None,
            "java",
            "/test.java",
            30,
            40,
            None,
            "test-repo",
        );

        let entities = vec![entity1, entity2];

        // Target line 50 is after both entities, should be assigned to closest (entity2)
        let idx = find_nearest_entity_by_line(&entities, 50);
        assert_eq!(idx, 1);
    }

    #[test]
    fn test_find_nearest_entity_by_line_before_all() {
        let entity1 = ParsedEntity::new(
            "Entity1",
            EntityKind::Class,
            "Entity1",
            None,
            None,
            "java",
            "/test.java",
            10,
            20,
            None,
            "test-repo",
        );
        let entity2 = ParsedEntity::new(
            "Entity2",
            EntityKind::Method,
            "Entity2",
            None,
            None,
            "java",
            "/test.java",
            30,
            40,
            None,
            "test-repo",
        );

        let entities = vec![entity1, entity2];

        // Target line 5 is before all entities, should be assigned to closest (entity1)
        let idx = find_nearest_entity_by_line(&entities, 5);
        assert_eq!(idx, 0);
    }

    #[test]
    fn test_find_nearest_entity_containment_preferred() {
        // Entity1 spans lines 10-20, Entity2 spans lines 30-40
        let entity1 = ParsedEntity::new(
            "Entity1",
            EntityKind::Class,
            "Entity1",
            None,
            None,
            "java",
            "/test.java",
            10,
            20,
            None,
            "test-repo",
        );
        let entity2 = ParsedEntity::new(
            "Entity2",
            EntityKind::Method,
            "Entity2",
            None,
            None,
            "java",
            "/test.java",
            30,
            40,
            None,
            "test-repo",
        );

        let entities = vec![entity1, entity2];

        // Target line 15 is CONTAINED in entity1 (10-20), should return index 0
        // even though it's closer to entity2's start (30)
        let idx = find_nearest_entity_by_line(&entities, 15);
        assert_eq!(
            idx, 0,
            "Line 15 should be assigned to entity1 (contained in 10-20)"
        );
    }

    #[test]
    fn test_find_nearest_entity_containment_chooses_smallest_range() {
        // Entity1 spans lines 5-50 (large range), Entity2 spans lines 20-30 (small range)
        let entity1 = ParsedEntity::new(
            "Entity1",
            EntityKind::Class,
            "Entity1",
            None,
            None,
            "java",
            "/test.java",
            5,
            50,
            None,
            "test-repo",
        );
        let entity2 = ParsedEntity::new(
            "Entity2",
            EntityKind::Method,
            "Entity2",
            None,
            None,
            "java",
            "/test.java",
            20,
            30,
            None,
            "test-repo",
        );

        let entities = vec![entity1, entity2];

        // Target line 25 is contained in both entities, should prefer entity2 (smallest range)
        let idx = find_nearest_entity_by_line(&entities, 25);
        assert_eq!(
            idx, 1,
            "Line 25 should be assigned to entity2 (smallest containing range)"
        );
    }
}
