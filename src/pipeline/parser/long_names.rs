//! Names longer than the indexes of Neo4j hold: a paragraph written as a
//! Markdown heading, a generated identifier, a route built from constants that
//! each double the one before.
//!
//! Neo4j refuses the batch such a name is in, which ended the run (issue
//! #291). The entity is indexed under a shortened name instead: the beginning
//! of its own, and a hash of the whole that tells it from others beginning so.

use std::collections::BTreeMap;

use tracing::warn;

use crate::db::graph::{MAX_RANGE_KEY_BYTES, MAX_TEXT_KEY_BYTES};
use crate::models::ParsedEntity;
use crate::pipeline::state::IndexState;

/// How much of the hash of a name ends its shortened form.
const HASH_DIGITS: usize = 16;

/// Shortens the names and the FQNs of `entities` that Neo4j would refuse, and
/// those of the types they are members of alike, with a warning for each file
/// that has some. The UUIDs stay those of the whole FQNs.
pub(super) fn shorten_long_names(entities: &mut [ParsedEntity]) {
    // By file, the line of the first one and how many there are.
    let mut shortened: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for entity in entities {
        // An index holds the FQN together with the name of the repository.
        let fqn_bytes = MAX_RANGE_KEY_BYTES.saturating_sub(entity.repo_name.len());
        let is_long = [
            shorten(&mut entity.fqn, fqn_bytes),
            shorten(&mut entity.name, MAX_TEXT_KEY_BYTES),
        ];
        if let Some(class) = &mut entity.enclosing_class_fqn {
            shorten(class, fqn_bytes);
        }
        if let Some(class) = &mut entity.enclosing_class {
            shorten(class, MAX_TEXT_KEY_BYTES);
        }
        if is_long.contains(&true) {
            let (line, count) = shortened
                .entry(entity.file_path.clone())
                .or_insert((entity.start_line, 0));
            *line = entity.start_line.min(*line);
            *count += 1;
        }
    }
    for (file, (line, count)) in shortened {
        warn!("{file}:{line}: name too long to index, shortened ({count} in this file)");
    }
}

/// Cuts `name` to `max` bytes, its hash included. Whether it was longer.
fn shorten(name: &mut String, max: usize) -> bool {
    if name.len() <= max {
        return false;
    }
    let hash = IndexState::hash_bytes(name.as_bytes());
    let end = format!("…{}", &hash[..HASH_DIGITS]);
    let mut kept = max.saturating_sub(end.len());
    while !name.is_char_boundary(kept) {
        kept -= 1;
    }
    name.truncate(kept);
    name.push_str(&end);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::EntityKind;
    use crate::pipeline::parser::{ParseConfig, parse_files};

    fn entity(name: &str, kind: EntityKind, class: Option<&str>) -> ParsedEntity {
        let fqn = class.map_or_else(|| name.to_string(), |class| format!("{class}.{name}"));
        let class = class.map(str::to_string);
        let mut entity = ParsedEntity::new(
            name,
            kind,
            fqn,
            None,
            None,
            "typescript",
            "a.ts",
            1,
            2,
            class.clone(),
            "repo",
        );
        entity.enclosing_class_fqn = class;
        entity
    }

    #[test]
    fn names_are_cut_between_characters_and_stay_apart() {
        for (letter, max) in [("a", 100), ("é", 100), ("é", 101), ("…", 99), ("𝒳", 98)] {
            let whole = [letter.repeat(200), letter.repeat(201)];
            let mut names = whole.clone();
            for name in &mut names {
                assert!(shorten(name, max));
                assert!(name.len() <= max && name.len() > max - 4, "{name}");
                assert!(name.starts_with(&letter.repeat(10)), "{name}");
            }
            assert_ne!(names[0], names[1]);
            let mut again = whole[0].clone();
            shorten(&mut again, max);
            assert_eq!(again, names[0]);
        }
        let mut fits = "a".repeat(100);
        assert!(!shorten(&mut fits, 100));
        assert_eq!(fits, "a".repeat(100));
    }

    /// What Neo4j indexes together fits, and a member still names its type.
    #[test]
    fn fqns_leave_room_for_the_name_of_the_repository() {
        let class = "A".repeat(MAX_RANGE_KEY_BYTES);
        let mut entities = [
            entity(&class, EntityKind::Class, None),
            entity("run", EntityKind::Method, Some(&class)),
            entity("short", EntityKind::Function, None),
            entity(
                &"b".repeat(MAX_TEXT_KEY_BYTES + 1),
                EntityKind::Function,
                None,
            ),
        ];
        let uuids = entities.clone().map(|entity| entity.uuid);
        shorten_long_names(&mut entities);

        assert_eq!(entities.clone().map(|entity| entity.uuid), uuids);
        for entity in &entities {
            assert!(entity.repo_name.len() + entity.fqn.len() <= MAX_RANGE_KEY_BYTES);
            assert!(entity.name.len() <= MAX_TEXT_KEY_BYTES);
        }
        let [class_entity, method, function, _] = &entities;
        assert_eq!(class_entity.name, class);
        assert_eq!(method.enclosing_class_fqn.as_ref(), Some(&class_entity.fqn));
        assert_eq!(method.enclosing_class.as_ref(), Some(&class_entity.name));
        assert_ne!(method.fqn, class_entity.fqn);
        assert_eq!(function.fqn, "short");
    }

    /// Issue #291: whatever gives a name, what leaves the parser fits.
    #[test]
    fn what_a_run_indexes_fits() {
        let root = tempfile::tempdir().expect("a repository");
        let long = |letter: &str| letter.repeat(9_000);
        // The route is of 32,768 bytes.
        let doubled: String = (0..13)
            .map(|i| format!("    static final String D{} = D{i} + D{i};\n", i + 1))
            .collect();
        let files = [
            ("notes.md", format!("# {}\n", long("a"))),
            ("page.html", format!("<p id=\"{}\"></p>\n", long("b"))),
            ("style.css", format!(".{} {{ color: red; }}\n", long("c"))),
            ("code.ts", format!("export function {}() {{}}\n", long("d"))),
            ("package.json", format!("{{\"name\": \"{}\"}}\n", long("e"))),
            (
                "Api.java",
                format!(
                    "class Api {{\n    static final String D0 = \"/abc\";\n{doubled}    \
                     @GetMapping(D13) void a() {{}}\n}}\n"
                ),
            ),
        ];
        let paths = files.each_ref().map(|(file, source)| {
            let path = root.path().join(file);
            std::fs::write(&path, source).expect("write a file");
            path
        });
        let config = ParseConfig {
            repo_root: root.path().to_path_buf(),
            repo_name: "repo".to_string(),
            ..ParseConfig::default()
        };
        let entities = parse_files(&paths, &config);
        for (file, _) in files {
            let mut of_file = entities.iter().filter(|entity| entity.file_path == file);
            assert!(of_file.any(|entity| entity.fqn.contains('…')), "{file}");
        }
        for entity in &entities {
            let bytes = entity.repo_name.len() + entity.fqn.len();
            assert!(
                bytes <= MAX_RANGE_KEY_BYTES,
                "{bytes} in {}",
                entity.file_path
            );
            assert!(entity.name.len() <= MAX_TEXT_KEY_BYTES);
        }
    }
}
