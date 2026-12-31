//! Names longer than the indexes of Neo4j hold: a paragraph written as a
//! Markdown heading, a generated identifier, a route built from constants that
//! each double the one before.
//!
//! Neo4j refuses the batch such a name is in, which ended the run (issue
//! #291). The entity is indexed under a shortened name instead: the beginning
//! of its own, and a hash of the whole that tells it from others beginning so.
//!
//! The names of code are shortened in the text of the files, before anything
//! reads it ([`shorten_names_in`]). A name is then one, whatever the language,
//! in its declaration and wherever a file refers to it (issue #305).

use std::collections::BTreeMap;

use tracing::warn;

use crate::db::graph::{MAX_RANGE_KEY_BYTES, MAX_TEXT_KEY_BYTES};
use crate::models::ParsedEntity;
use crate::pipeline::state::IndexState;

/// The longest identifier indexed as it is written. An FQN holds several: that
/// of a method, of its type, of another one around it.
const MAX_NAME_BYTES: usize = MAX_RANGE_KEY_BYTES / 4;

/// The longest path of a type. The name of a member and that of the repository
/// fit after it.
const MAX_PATH_BYTES: usize = MAX_RANGE_KEY_BYTES - MAX_NAME_BYTES - 300;

/// How many digits end a shortened name, after a `_`: any of 64 bits.
const HASH_DIGITS: usize = 20;

/// What separates the names of a path: `qa.Repo.open`, `qa::Repo::open`.
const SEPARATORS: [char; 2] = ['.', ':'];

/// `text` with its long names shortened, each to another one that every grammar
/// reads as a name ([`shorten_path`]).
pub(crate) fn shorten_names_in(text: String) -> String {
    let is_of_path = |c: char| c.is_alphanumeric() || c == '_' || SEPARATORS.contains(&c);
    let may_be_of_one = |byte: &u8| !byte.is_ascii() || is_of_path(char::from(*byte));
    // A path that is too long covers one of these parts, which few texts have.
    let (parts, _) = text.as_bytes().as_chunks::<{ MAX_NAME_BYTES / 2 }>();
    if !parts.iter().any(|part| part.iter().all(may_be_of_one)) {
        return text;
    }
    let mut short = String::with_capacity(text.len());
    for part in text.split_inclusive(|c| !is_of_path(c)) {
        let path = part.trim_end_matches(|c| !is_of_path(c));
        short.push_str(&shorten_path(path));
        short.push_str(&part[path.len()..]);
    }
    short
}

/// `path` with its names of more than [`MAX_NAME_BYTES`] shortened, numbers
/// aside. Where one makes it longer than [`MAX_PATH_BYTES`], what comes before
/// is shortened too: the path of a type is still what those of its members
/// start with, and each one ends with its name.
fn shorten_path(path: &str) -> String {
    let mut short = String::new();
    for part in path.split_inclusive(SEPARATORS) {
        let mut name = part.trim_end_matches(SEPARATORS).to_string();
        let separator = &part[name.len()..];
        if !name.starts_with(|c: char| c.is_ascii_digit()) {
            shorten(&mut name, MAX_NAME_BYTES);
        }
        if !name.is_empty() && short.len() + name.len() > MAX_PATH_BYTES {
            let before = short.split_off(short.trim_end_matches(SEPARATORS).len());
            shorten(&mut short, MAX_NAME_BYTES);
            short.push_str(&before);
        }
        short.push_str(&name);
        short.push_str(separator);
    }
    short
}

/// Shortens the names and the FQNs of `entities` that Neo4j would refuse, and
/// those of the types they are members of alike, with a warning for each file
/// that has some. The UUIDs stay those of the FQNs the parsers gave.
pub(super) fn shorten_long_names(entities: &mut [ParsedEntity]) {
    // By file, the line of the first one and how many there are.
    let mut shortened: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for entity in entities {
        // An index holds the FQN together with the name of the repository.
        let fqn_bytes = MAX_RANGE_KEY_BYTES.saturating_sub(entity.repo_name.len());
        shorten_fqn(&mut entity.fqn, fqn_bytes, entity.kind.is_type_like());
        shorten(&mut entity.name, MAX_TEXT_KEY_BYTES);
        if let Some(class) = &mut entity.enclosing_class_fqn {
            shorten_fqn(class, fqn_bytes, true);
        }
        if let Some(class) = &mut entity.enclosing_class {
            shorten(class, MAX_TEXT_KEY_BYTES);
        }
        if is_shortened(&entity.fqn) || is_shortened(&entity.name) {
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

/// Shortens the FQN of a type, or what comes before its name in another, then
/// whatever is still longer than `max` bytes.
fn shorten_fqn(fqn: &mut String, max: usize, is_type: bool) {
    if fqn.len() > MAX_PATH_BYTES {
        let name = fqn.rfind(SEPARATORS).map_or(0, |at| at + 1);
        let end = if is_type { fqn.len() } else { name };
        *fqn = shorten_path(&fqn[..end]) + &fqn[end..];
    }
    shorten(fqn, max);
}

/// Cuts `name` to `max` bytes, its hash included, when it is longer. The hash
/// is in decimal: a name in capitals stays one.
fn shorten(name: &mut String, max: usize) {
    if name.len() <= max {
        return;
    }
    let hash = IndexState::hash_bytes(name.as_bytes());
    let hash = u64::from_str_radix(&hash[..16], 16).unwrap_or_default();
    let mut kept = max.saturating_sub(HASH_DIGITS + 1);
    while !name.is_char_boundary(kept) {
        kept -= 1;
    }
    name.truncate(name[..kept].trim_end_matches(SEPARATORS).len());
    name.push_str(&format!("_{hash:0HASH_DIGITS$}"));
}

/// Whether [`shorten`] cut a name of `path`: one ends with a hash. The `_`
/// before it is markup in Markdown.
fn is_shortened(path: &str) -> bool {
    let shortest = MAX_NAME_BYTES - char::MAX.len_utf8();
    let has_hash = |name: &str| {
        let digits = name.bytes().rev().take_while(u8::is_ascii_digit);
        digits.count() >= HASH_DIGITS
    };
    path.len() > shortest && path.split(|c: char| !c.is_alphanumeric()).any(has_hash)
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
                shorten(name, max);
                assert!(name.len() <= max && name.len() > max - 4, "{name}");
                assert!(name.starts_with(&letter.repeat(10)), "{name}");
            }
            assert_ne!(names[0], names[1]);
            let mut again = whole[0].clone();
            shorten(&mut again, max);
            assert_eq!(again, names[0]);
        }
        let mut fits = "a".repeat(100);
        shorten(&mut fits, 100);
        assert_eq!(fits, "a".repeat(100));
    }

    /// A name is told from the others of a text by what is around it alone.
    #[test]
    fn a_name_is_shortened_alike_wherever_it_is_written() {
        for name in ["Name_é", "LIMIT_"] {
            let long = name.repeat(2_000);
            let short = shorten_names_in(long.clone());
            assert!(short.len() <= MAX_NAME_BYTES && short.starts_with(name));
            assert_eq!(short == short.to_uppercase(), name == "LIMIT_", "{short}");
            for written in [
                "class NAME {}",
                "this.NAME()",
                "a.NAME.b",
                "a::NAME::b",
                "[...NAME]",
                "x:NAME,y",
                "\"$NAME/x\"",
                "NAME$",
                "é NAME",
            ] {
                let with = |name: &str| written.replace("NAME", name);
                assert_eq!(shorten_names_in(with(&long)), with(&short), "{written}");
            }
            assert_eq!(shorten_names_in(short.clone()), short);
        }
    }

    #[test]
    fn a_text_without_a_long_name_stays_as_it_is() {
        for text in [
            "a".repeat(MAX_NAME_BYTES),
            format!("0x{}", "f".repeat(9_000)),
            format!("n = {};", "9".repeat(9_000)),
            "a-".repeat(9_000),
            "_ ".repeat(9_000),
        ] {
            assert_eq!(shorten_names_in(text.clone()), text);
        }
        let ordinary = "fn main() { run(); }\n".repeat(1_000);
        let place = ordinary.as_ptr();
        let read = shorten_names_in(ordinary);
        assert_eq!(read.as_ptr(), place, "copied");
    }

    /// The resolver looks for a member by the FQN of its type and its own name.
    #[test]
    fn the_fqn_of_a_member_is_that_of_its_type_then_its_name() {
        for bytes in [100, 5_600, 5_690, 5_700, 5_710, 7_990, 9_000, 30_000] {
            let mut path = "pkg.".repeat(bytes / 4 - 2);
            path.push_str(&"T".repeat(bytes - path.len()));
            let name = "m".repeat(200);
            let mut entities = [
                entity(&path, EntityKind::Class, None),
                entity(&name, EntityKind::Method, Some(&path)),
            ];
            shorten_long_names(&mut entities);
            let [class, method] = &entities;
            assert_eq!(method.fqn, format!("{}.{name}", class.fqn), "{bytes}");
            assert_eq!(method.enclosing_class_fqn.as_ref(), Some(&class.fqn));
            assert!(path.ends_with(&class.fqn[class.fqn.len() - 9..]), "{bytes}");
            assert_eq!(shorten_names_in(path), class.fqn);
        }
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
        let mut of_long_repo = entity(&"r".repeat(5_000), EntityKind::Class, None);
        of_long_repo.repo_name = "r".repeat(4_000);
        shorten_long_names(std::slice::from_mut(&mut of_long_repo));
        assert_eq!(of_long_repo.fqn.len(), 4_000);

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
            assert!(of_file.any(|entity| is_shortened(&entity.fqn)), "{file}");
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
