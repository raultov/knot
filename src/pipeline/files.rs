//! File classification and path utilities for the indexing pipeline.
//!
//! This module handles the logic for determining which files need to be indexed,
//! deleted, or remain unchanged based on the persistent index state.

use anyhow::Result;
use std::path::{Path, PathBuf};
use tracing::info;

use crate::pipeline::input::{
    BUILD_SYSTEM_NAMES, SUPPORTED_EXTENSIONS, is_build_system_json, is_config_extension,
};
use crate::pipeline::parser::long_names::shorten_names_in;
use crate::pipeline::state::{FileDependencies, IndexState, ReadHashes};

/// Type alias for file classification result: (unchanged, modified, added, deleted)
pub type FileClassification = (Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>, Vec<String>);

/// Check if a file path refers to a supported source file.
/// When `include_config_files` is `false`, configuration files (`.yml`, `.yaml`,
/// `.json`, `.properties`, `.tpl`) are excluded except for build-system files
/// like `package.json` and `tsconfig.json`.
pub fn is_supported_file(path: &Path, include_config_files: bool) -> bool {
    // Match by extension first
    if let Some(ext) = path.extension().and_then(|e| e.to_str())
        && SUPPORTED_EXTENSIONS.contains(&ext)
    {
        // Config extensions are only supported when the flag is on
        if is_config_extension(ext) && !include_config_files {
            // .json with build-system filenames are always included
            if ext == "json"
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
                && is_build_system_json(name)
            {
                return true;
            }
            return false;
        }
        return true;
    }
    // Match by filename for extensionless or non-standard files
    if let Some(name) = path.file_name().and_then(|n| n.to_str())
        && BUILD_SYSTEM_NAMES.contains(&name)
    {
        return true;
    }
    false
}

/// How many names the paths `a` and `b` start with are the same: the directories
/// both are in, for two files.
pub(crate) fn shared_directories(a: &str, b: &str) -> usize {
    let both = a.split('/').zip(b.split('/'));
    both.take_while(|(a, b)| a == b).count()
}

/// The directory called `src` that holds the sources of the module the
/// repo-relative `file` is in, the innermost one: `orders/src`.
pub(crate) fn sources_directory(file: &str) -> Option<&str> {
    let mut directories = file.match_indices('/').map(|(end, _)| &file[..end]);
    directories.rfind(|directory| *directory == "src" || directory.ends_with("/src"))
}

/// Classify files into unchanged, modified, added, and deleted categories.
///
/// `repo_root` is the canonicalized repo root used by `to_repo_relative` to
/// compute the keys persisted in `index_state` (see
/// `docs/specs/relative_file_paths.md` §3.2).
pub fn classify_files_for_indexing(
    all_files: &[PathBuf],
    index_state: &IndexState,
    clean_mode: bool,
    repo_root: &Path,
) -> Result<FileClassification> {
    if clean_mode {
        Ok((vec![], vec![], all_files.to_vec(), vec![]))
    } else {
        index_state.classify_files(all_files, repo_root)
    }
}

/// Calculate which files should be deleted from the databases before re-indexing.
///
/// Only files that already exist in the database need to be removed: deleted and
/// modified files. Added files have never been indexed, so including them here
/// would trigger pointless sequential delete operations.
///
/// Both lists are returned as the repo-relative keys stored in the databases:
/// `deleted` already holds them (index-state keys), while `modified` holds the
/// discovered paths under `repo_root`, which never match a stored `file_path`
/// (issue #53).
pub fn calculate_files_to_delete(
    deleted: &[String],
    modified: &[PathBuf],
    repo_root: &Path,
) -> Vec<String> {
    let mut files_to_delete = deleted.to_vec();
    files_to_delete.extend(modified.iter().map(|p| to_repo_relative(p, repo_root)));
    files_to_delete
}

/// Calculate which files need to be parsed and indexed.
pub fn calculate_files_to_parse(added: Vec<PathBuf>, modified: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut files_to_parse = Vec::new();
    files_to_parse.extend(added);
    files_to_parse.extend(modified);
    files_to_parse
}

/// The files a run parsed, with the hash of the content the parser read
/// from each and the files each depends on (see
/// [`IndexState::update_files`]).
#[derive(Clone, Copy)]
pub struct ParsedFiles<'a> {
    pub paths: &'a [PathBuf],
    pub read_hashes: &'a ReadHashes,
    pub dependencies: &'a FileDependencies,
}

/// Update index state and log completion.
///
/// `repo_root` is the canonicalized repo root used to compute relative keys
/// (see `docs/specs/relative_file_paths.md` §3.2). `repo_path` is the raw
/// input path used to locate the state file on disk (its canonical form is
/// what `repo_root` should be).
#[expect(
    clippy::too_many_arguments,
    reason = "function is verbose but correct — extraction deferred"
)]
pub fn update_index_state(
    index_state: &mut IndexState,
    parsed: ParsedFiles<'_>,
    deleted_files: &[String],
    repo_path: &str,
    repo_root: &Path,
    embedded_count: usize,
    embed_model: &str,
) -> Result<()> {
    info!("Updating index state...");
    index_state.update_files(
        parsed.paths,
        parsed.read_hashes,
        parsed.dependencies,
        repo_root,
    );
    index_state.remove_files(deleted_files);
    // Record the model that produced this run's vectors (the Neo4j marker
    // is the authority; this is the belt-and-braces copy in index_state).
    index_state.embed_model = Some(embed_model.to_owned());
    index_state.unfinished_run = false;
    index_state.save(repo_path)?;

    if embedded_count > 0 {
        info!(
            "Incremental update complete! Processed {} entities from {} file(s).",
            embedded_count,
            parsed.paths.len()
        );
    } else if !deleted_files.is_empty() {
        info!(
            "Incremental update complete! Removed {} stale file(s).",
            deleted_files.len()
        );
    }

    Ok(())
}

/// Convert an absolute file path into the canonical repo-relative form
/// (POSIX separators, no leading "./"). `repo_root` must be canonicalized
/// by the caller (once per run). Returns the absolute path unchanged and
/// logs a warning if `path` is not under `repo_root` (rule R5).
///
/// Rules enforced (see `docs/specs/relative_file_paths.md` §1):
/// - R1: relative to canonicalized `repo_root`
/// - R2: POSIX separators always (Windows `\` walks are normalized)
/// - R3: no leading `./`, no trailing `/`
/// - R4: a file at the repo root stores its bare filename
/// - R5: paths outside the repo root fall back to the absolute path with a warn
pub fn to_repo_relative(path: &Path, repo_root: &Path) -> String {
    match path.strip_prefix(repo_root) {
        Ok(rel) => {
            let mut s = rel.to_string_lossy().to_string();
            s = s.replace('\\', "/");
            s = s.trim_start_matches("./").to_string();
            s = s.trim_end_matches('/').to_string();
            if s.is_empty() {
                // Degenerate: path == repo_root itself. Not reachable for
                // discovered files (only files are parsed), but be defensive
                // — return the basename so we never produce an empty string.
                rel.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| rel.to_string_lossy().into_owned())
            } else {
                s
            }
        }
        Err(_) => {
            tracing::warn!(
                "Path {} is not under repo root {}; storing absolute path (rule R5)",
                path.display(),
                repo_root.display()
            );
            path.to_string_lossy().replace('\\', "/").to_string()
        }
    }
}

/// The text of the source file at `path` ([`decode_source`]).
pub(crate) fn read_source(path: &Path) -> std::io::Result<String> {
    Ok(decode_source(&std::fs::read(path)?))
}

/// The text of a source file. The first bytes of a file written on Windows may
/// say it is in UTF-16. A NUL is read as a space: the grammars take one, valid
/// in a string, for the end of the file, and Neo4j stores none. A name too long
/// for its indexes is read shortened.
pub(crate) fn decode_source(bytes: &[u8]) -> String {
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let (pairs, _) = bytes.as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|pair| unit(*pair)).collect();
        String::from_utf16_lossy(&units)
    };
    let text = match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    };
    let text = if text.contains('\0') {
        text.replace('\0', " ")
    } else {
        text
    };
    shorten_names_in(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn directories_are_shared_from_the_root() {
        for (a, b, shared) in [
            ("src/a.c", "src/b.c", 1),
            ("src/a/a.c", "src/a/b.c", 2),
            ("src/a/a.c", "src/b/b.c", 1),
            ("a.c", "b.c", 0),
            ("a.c", "src/b.c", 0),
            ("srcs/a.c", "src/b.c", 0),
        ] {
            assert_eq!(shared_directories(a, b), shared, "{a} {b}");
        }
    }

    #[test]
    fn the_sources_of_a_module_are_in_its_src() {
        for (file, sources) in [
            ("orders/src/main/java/qa/A.java", Some("orders/src")),
            ("src/A.java", Some("src")),
            ("a/src/it/b/src/A.java", Some("a/src/it/b/src")),
            ("srcs/A.java", None),
            ("mysrc/A.java", None),
            ("src", None),
            ("A.java", None),
        ] {
            assert_eq!(sources_directory(file), sources, "{file}");
        }
    }

    #[test]
    fn test_calculate_files_to_delete() {
        let deleted = vec!["deleted.java".to_string()];
        let modified = vec![PathBuf::from("modified.ts")];
        let added = vec![PathBuf::from("added.tsx")];

        let to_delete = calculate_files_to_delete(&deleted, &modified, Path::new(""));

        // Only deleted and modified files should be returned.
        // Added files are skipped — they have never been indexed.
        assert_eq!(to_delete.len(), 2);
        assert!(to_delete.contains(&"deleted.java".to_string()));
        assert!(to_delete.contains(&"modified.ts".to_string()));
        assert!(!to_delete.contains(&"added.tsx".to_string()));
        // Verify the `added` input does not affect the output.
        let _ = added;
    }

    #[test]
    fn test_calculate_files_to_parse() {
        let added = vec![PathBuf::from("added.java")];
        let modified = vec![PathBuf::from("modified.ts")];

        let to_parse = calculate_files_to_parse(added, modified);

        assert_eq!(to_parse.len(), 2);
        assert_eq!(to_parse[0], PathBuf::from("added.java"));
        assert_eq!(to_parse[1], PathBuf::from("modified.ts"));
    }

    #[test]
    fn test_classify_files_for_indexing_clean_mode() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo_root = temp_dir.path();
        let all_files = vec![repo_root.join("src/main.rs"), repo_root.join("src/lib.rs")];
        let index_state = IndexState::default();

        let (unchanged, modified, added, deleted) =
            classify_files_for_indexing(&all_files, &index_state, true, repo_root).unwrap();

        assert_eq!(unchanged.len(), 0);
        assert_eq!(modified.len(), 0);
        assert_eq!(added.len(), 2);
        assert_eq!(deleted.len(), 0);
    }

    #[test]
    fn test_classify_files_for_indexing_no_clean() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo_root = temp_dir.path();
        let file1 = repo_root.join("file1.ts");
        let _all_files = [file1.clone()];

        let mut index_state = IndexState::default();
        // Simulate file1 being already indexed (relative key).
        index_state
            .file_hashes
            .insert("file1.ts".to_string(), "old_hash".to_string());

        // Note: we can't easily test the full classification here without mock files on disk
        // because classify_files calls compute_file_hash.
    }

    #[test]
    fn test_update_index_state_logic() {
        let mut index_state = IndexState::default();
        let deleted_files = vec!["old.java".to_string()];

        let temp_dir = tempfile::tempdir().unwrap();
        let temp_repo = temp_dir.path().to_str().unwrap();
        let repo_root = temp_dir.path();

        let fake_file = temp_dir.path().join("new.ts");
        let read_hashes: ReadHashes = [(fake_file.clone(), IndexState::hash_bytes(b"content"))]
            .into_iter()
            .collect();

        let result = update_index_state(
            &mut index_state,
            ParsedFiles {
                paths: &[fake_file],
                read_hashes: &read_hashes,
                dependencies: &FileDependencies::new(),
            },
            &deleted_files,
            temp_repo,
            repo_root,
            10,
            "AllMiniLML6V2",
        );

        assert!(result.is_ok());
        assert_eq!(index_state.file_hashes.len(), 1);
        assert!(!index_state.file_hashes.contains_key("old.java"));
        assert!(index_state.file_hashes.contains_key("new.ts"));
        // save() records the producing model.
        assert_eq!(index_state.embed_model.as_deref(), Some("AllMiniLML6V2"));
    }

    #[test]
    fn test_calculate_files_to_delete_edge_cases() {
        let root = Path::new("");
        let to_delete = calculate_files_to_delete(&[], &[], root);
        assert!(to_delete.is_empty());

        let to_delete = calculate_files_to_delete(&["a.ts".to_string()], &[], root);
        assert_eq!(to_delete, vec!["a.ts".to_string()]);

        let to_delete = calculate_files_to_delete(&[], &[PathBuf::from("m.ts")], root);
        assert_eq!(to_delete, vec!["m.ts".to_string()]);

        // Mixed input: both deleted and modified files are included.
        let to_delete =
            calculate_files_to_delete(&["del.ts".to_string()], &[PathBuf::from("m.ts")], root);
        assert_eq!(to_delete.len(), 2);
        assert!(to_delete.contains(&"del.ts".to_string()));
        assert!(to_delete.contains(&"m.ts".to_string()));
    }

    /// Issue #53: modified files are discovered under the repository root,
    /// while the databases store repo-relative paths. The keys to delete must
    /// be the stored ones, or the old entities of a modified file survive.
    #[test]
    fn test_calculate_files_to_delete_makes_modified_paths_repo_relative() {
        let root = Path::new("/work/repo");
        let to_delete = calculate_files_to_delete(
            &["src/gone.rs".to_string()],
            &[PathBuf::from("/work/repo/src/cli/main.rs")],
            root,
        );
        assert_eq!(to_delete, vec!["src/gone.rs", "src/cli/main.rs"]);

        let relative_root = Path::new("tests/fixture");
        let to_delete = calculate_files_to_delete(
            &[],
            &[PathBuf::from("tests/fixture/src/Ledger.java")],
            relative_root,
        );
        assert_eq!(to_delete, vec!["src/Ledger.java"]);
    }

    #[test]
    fn test_classify_files_for_indexing_no_clean_unchanged() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo_root = temp_dir.path();
        let file1 = repo_root.join("file1.ts");
        fs::write(&file1, "content").unwrap();

        let all_files = [file1.clone()];
        let mut index_state = IndexState::default();

        let hash = IndexState::compute_file_hash(&file1).unwrap();
        // State keys are relative.
        index_state
            .file_hashes
            .insert(to_repo_relative(&file1, repo_root), hash);

        let (unchanged, modified, added, deleted) =
            classify_files_for_indexing(&all_files, &index_state, false, repo_root).unwrap();

        assert_eq!(unchanged.len(), 1);
        assert_eq!(modified.len(), 0);
        assert_eq!(added.len(), 0);
        assert_eq!(deleted.len(), 0);
    }

    #[test]
    fn test_calculate_files_to_parse_combinations() {
        let added = vec![PathBuf::from("a.ts")];
        let modified = vec![PathBuf::from("m.ts")];

        let to_parse = calculate_files_to_parse(added, modified);
        assert_eq!(to_parse.len(), 2);
        assert!(to_parse.contains(&PathBuf::from("a.ts")));
        assert!(to_parse.contains(&PathBuf::from("m.ts")));

        let to_parse_empty = calculate_files_to_parse(vec![], vec![]);
        assert!(to_parse_empty.is_empty());
    }

    #[test]
    fn test_is_supported_file() {
        assert!(is_supported_file(Path::new("test.java"), true));
        assert!(is_supported_file(Path::new("test.ts"), true));
        assert!(is_supported_file(Path::new("test.tsx"), true));
        assert!(is_supported_file(Path::new("test.cts"), true));
        assert!(is_supported_file(Path::new("test.js"), true));
        assert!(is_supported_file(Path::new("test.mjs"), true));
        assert!(is_supported_file(Path::new("test.cjs"), true));
        assert!(is_supported_file(Path::new("test.jsx"), true));
        assert!(is_supported_file(Path::new("test.rs"), true));

        assert!(!is_supported_file(Path::new("test.txt"), true));
        assert!(!is_supported_file(Path::new("test"), true));
        assert!(!is_supported_file(Path::new("test.java.bak"), true));
    }

    // ---- §10.1 unit tests for to_repo_relative ----

    #[test]
    fn test_to_repo_relative_nested_file() {
        let root = Path::new("/repo");
        let path = Path::new("/repo/src/a/b.rs");
        assert_eq!(to_repo_relative(path, root), "src/a/b.rs");
    }

    #[test]
    fn test_to_repo_relative_root_file() {
        let root = Path::new("/repo");
        let path = Path::new("/repo/Cargo.toml");
        assert_eq!(to_repo_relative(path, root), "Cargo.toml");
    }

    #[test]
    fn test_to_repo_relative_trailing_slash_root() {
        let root = Path::new("/repo/");
        let path = Path::new("/repo/a/b/c.rs");
        // Path::strip_prefix handles trailing-slash roots transparently.
        assert_eq!(to_repo_relative(path, root), "a/b/c.rs");
    }

    #[test]
    fn test_to_repo_relative_backslash_normalization() {
        // R2: POSIX separators always. `\` from Windows walks is converted.
        let root = Path::new("C:\\repo");
        let path_str = "C:\\repo\\src\\lib.rs";
        let path = Path::new(path_str);
        let result = to_repo_relative(path, root);
        assert!(
            !result.contains('\\'),
            "backslash should be converted to forward slash, got {result}"
        );
        assert!(result.contains("src/lib.rs"), "got {result}");
    }

    #[test]
    fn test_to_repo_relative_outside_root_falls_back_absolute() {
        // R5: paths outside the root fall back to absolute with a warn.
        let root = Path::new("/repo");
        let path = Path::new("/elsewhere/x.rs");
        let result = to_repo_relative(path, root);
        assert!(
            result.contains("/elsewhere/x.rs"),
            "expected absolute passthrough, got {result}"
        );
    }

    #[test]
    fn test_to_repo_relative_no_leading_dot_slash() {
        // R3: no leading "./".
        let root = Path::new("/repo");
        let path = Path::new("/repo/./src/lib.rs");
        let result = to_repo_relative(path, root);
        assert!(
            !result.starts_with("./"),
            "result must not have leading ./: got {result}"
        );
        assert!(result.contains("src/lib.rs"), "got {result}");
    }

    #[test]
    fn test_to_repo_relative_no_trailing_slash() {
        // R3: no trailing "/".
        let root = Path::new("/repo");
        let path = Path::new("/repo/dir/");
        let result = to_repo_relative(path, root);
        assert!(
            !result.ends_with('/'),
            "result must not have trailing /: got {result}"
        );
    }

    /// Files written on Windows may be in UTF-16 or start with a mark, and a
    /// string may hold a NUL.
    #[test]
    fn a_source_file_is_read_in_its_encoding() {
        let text = "class Año { }\n";
        let units = |swap: bool| -> Vec<u8> {
            let bytes = |unit: u16| {
                if swap {
                    unit.to_be_bytes()
                } else {
                    unit.to_le_bytes()
                }
            };
            text.encode_utf16().flat_map(bytes).collect()
        };
        for (mark, bytes) in [
            (&[0xFF, 0xFE][..], units(false)),
            (&[0xFE, 0xFF], units(true)),
            (&[0xEF, 0xBB, 0xBF], text.as_bytes().to_vec()),
            (&[], text.as_bytes().to_vec()),
        ] {
            assert_eq!(decode_source(&[mark, bytes.as_slice()].concat()), text);
        }
        assert_eq!(decode_source(b"a = \"\0\" \xE9"), "a = \" \" \u{FFFD}");
        assert_eq!(decode_source(b""), "");
    }
}
