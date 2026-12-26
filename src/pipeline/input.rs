//! Stage 1 — Input: source file discovery.
//!
//! Uses the `ignore` crate to walk a directory tree while respecting
//! `.gitignore`, `.ignore`, and other standard ignore files.

use anyhow::Result;
use ignore::WalkBuilder;
use std::path::{Path, PathBuf};
use tracing::{debug, info, warn};

use crate::pipeline::files::to_repo_relative;
use crate::pipeline::state::STATE_DIR;

/// Source-code file extensions — always indexed.
const CORE_EXTENSIONS: &[&str] = &[
    "java", "ts", "tsx", "cts", "js", "mjs", "cjs", "jsx", "kt", "kts", "py", "pyi", "pyw", "html",
    "htm", "css", "scss", "sass", "rs", "groovy", "gradle", "c", "h", "cpp", "hpp", "cc", "cxx",
    "hh", "hxx", "m", "mm", "cs", "md", "markdown", "vcl", "vtc", "vcc", "csproj",
];

/// Configuration / Kubernetes / Helm file extensions — indexed only when
/// `--include-config-files` is set.
const CONFIG_EXTENSIONS: &[&str] = &["yml", "yaml", "json", "properties", "tpl"];

/// Union of [`CORE_EXTENSIONS`] and [`CONFIG_EXTENSIONS`] — the single source
/// of truth for all supported languages across the indexing pipeline.
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    // Core
    "java",
    "ts",
    "tsx",
    "cts",
    "js",
    "mjs",
    "cjs",
    "jsx",
    "kt",
    "kts",
    "py",
    "pyi",
    "pyw",
    "html",
    "htm",
    "css",
    "scss",
    "sass",
    "rs",
    "groovy",
    "gradle",
    "c",
    "h",
    "cpp",
    "hpp",
    "cc",
    "cxx",
    "hh",
    "hxx",
    "m",
    "mm",
    "cs",
    "md",
    "markdown",
    "vcl",
    "vtc",
    "vcc",
    "csproj",
    // Config
    "yml",
    "yaml",
    "json",
    "properties",
    "tpl",
];

/// Lock/config file names to exclude from indexing (prevent indexing large generated files).
const EXCLUDED_NAMES: &[&str] = &[
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "Cargo.lock",
    "composer.lock",
    "Gemfile.lock",
    "poetry.lock",
    "Pipfile.lock",
];

/// Maximum file size in bytes for indexing (500 KB).
/// Files larger than this are skipped to prevent indexing data dumps or generated files.
const MAX_FILE_SIZE: u64 = 500 * 1024;

/// Filenames that are always discovered, even when config files are excluded.
/// These are build-system / project-identity files, not generic configuration.
pub(crate) const BUILD_SYSTEM_NAMES: &[&str] = &[
    "Jenkinsfile",
    "pom.xml",
    "Cargo.toml",
    "package.json",
    "tsconfig.json",
    "Directory.Packages.props",
];

/// Check whether a filename (with `.json` extension) is a build-system file
/// that should always be indexed.
pub(crate) fn is_build_system_json(filename: &str) -> bool {
    filename == "package.json" || filename == "tsconfig.json"
}

/// Check whether an extension requires `--include-config-files` to be indexed.
pub(crate) fn is_config_extension(ext: &str) -> bool {
    CONFIG_EXTENSIONS.contains(&ext)
}

/// Whether `entry` is a `.knot/` directory below the walk root: knot's own
/// index state and model cache, never repository content (issue #60).
fn is_knot_state_dir(entry: &ignore::DirEntry) -> bool {
    entry.depth() > 0
        && entry.file_type().is_some_and(|t| t.is_dir())
        && entry.file_name() == STATE_DIR
}

/// Whether `dir` is in a git (or Jujutsu) work tree: it or a directory above
/// it holds the repository.
fn is_in_git_work_tree(dir: &Path) -> bool {
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    dir.ancestors()
        .any(|dir| dir.join(".git").exists() || dir.join(".jj").exists())
}

/// Recursively discover all supported source files under `repo_path`.
///
/// Respects `.gitignore` and other ignore files found during traversal. In a
/// git work tree, those of the directories above `repo_path` apply too, up to
/// its root. A tree without git (a release tarball, a `git archive` export)
/// follows its own `.gitignore` files all the same (issue #188), but none
/// from outside it, which belong to something else (a home directory's
/// dotfiles).
/// When `include_config_files` is `false`, configuration and K8s/Helm files
/// (`.yml`, `.yaml`, `.json`, `.properties`, `.tpl`) are excluded, except for
/// build-system files like `package.json` and `tsconfig.json`.
///
/// Only regular files are returned: symlinks are never followed, so a link
/// to a file outside the repository cannot reach the index (issue #58), and
/// `.knot/` directories are skipped.
///
/// Returns absolute [`PathBuf`]s sorted for deterministic processing order.
pub fn discover_files(repo_path: &str, include_config_files: bool) -> Result<Vec<PathBuf>> {
    let files = list_indexable_files(repo_path, include_config_files)?;
    info!(
        "Discovered {} source files under '{}'",
        files.len(),
        repo_path
    );
    Ok(files)
}

/// [`discover_files`] without its log line: the files the parser may read
/// besides those it parses (route constants, application configuration)
/// must be among them, so nothing from an ignored file or through a symlink
/// reaches the index (issues #85, #86).
pub(crate) fn list_indexable_files(
    repo_path: &str,
    include_config_files: bool,
) -> Result<Vec<PathBuf>> {
    use std::collections::HashSet;

    let in_work_tree = is_in_git_work_tree(Path::new(repo_path));
    let mut files: Vec<PathBuf> = WalkBuilder::new(repo_path)
        .hidden(false)
        .require_git(in_work_tree)
        .parents(in_work_tree)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .filter_entry(|entry| !is_knot_state_dir(entry))
        .build()
        .filter_map(|entry| {
            let entry = entry.ok()?;

            // The entry's own type: a symlink is not a file, whatever it
            // points at.
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                return None;
            }
            let path = entry.path().to_path_buf();

            // Exclude lock files and generated files by name
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && EXCLUDED_NAMES.contains(&name)
            {
                debug!("Skipping excluded file: {}", name);
                return None;
            }

            // File size check — skip files > 500KB
            if let Ok(metadata) = std::fs::metadata(&path)
                && metadata.len() > MAX_FILE_SIZE
            {
                debug!(
                    "Skipping file over size limit ({} bytes): {}",
                    metadata.len(),
                    path.display()
                );
                return None;
            }

            // Match by extension first
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                if CORE_EXTENSIONS.contains(&ext) {
                    return Some(path);
                }

                if is_config_extension(ext) {
                    // .json files that are build-system files are always included
                    if ext == "json" && !include_config_files {
                        if let Some(name) = path.file_name().and_then(|n| n.to_str())
                            && is_build_system_json(name)
                        {
                            return Some(path);
                        }
                        // Skip other .json files when config is disabled
                        return None;
                    }

                    // Other config extensions: only include when flag is set
                    if include_config_files {
                        return Some(path);
                    }
                    return None;
                }
            }

            // Match by filename for extensionless or non-standard files
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && BUILD_SYSTEM_NAMES.contains(&name)
            {
                return Some(path);
            }

            None
        })
        .collect();

    // Deduplicate (some files match both extension and filename)
    let mut seen = HashSet::new();
    files.retain(|p| seen.insert(p.clone()));

    files.sort();

    Ok(files)
}

/// The files [`list_indexable_files`] returns under `root`, configuration
/// files among them only with `include_config_files`, as repo-relative
/// paths; none, with a warning, when `root` cannot be listed.
pub(crate) fn list_repo_relative(root: &Path, include_config_files: bool) -> Vec<String> {
    match root
        .to_str()
        .map(|r| list_indexable_files(r, include_config_files))
    {
        Some(Ok(listed)) => listed
            .iter()
            .map(|path| to_repo_relative(path, root))
            .collect(),
        Some(Err(e)) => {
            warn!("Cannot list the files of {}: {e}", root.display());
            Vec::new()
        }
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn test_discover_files_basic() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        // Create supported files
        fs::write(dir.path().join("test.java"), "public class Test {}").unwrap();
        fs::write(dir.path().join("app.ts"), "export class App {}").unwrap();
        fs::write(
            dir.path().join("component.tsx"),
            "export const Comp = () => {}",
        )
        .unwrap();
        fs::write(dir.path().join("legacy.cts"), "module.exports = {}").unwrap();
        fs::write(dir.path().join("vanilla.js"), "console.log('test')").unwrap();
        fs::write(dir.path().join("module.mjs"), "export {}").unwrap();
        fs::write(dir.path().join("service.kt"), "class Service {}").unwrap();
        fs::write(dir.path().join("main.py"), "def main(): pass").unwrap();
        fs::write(dir.path().join("stub.pyi"), "def foo() -> None: ...").unwrap();
        fs::write(dir.path().join("gui.pyw"), "import tkinter").unwrap();
        fs::write(dir.path().join("readme.md"), "# Readme").unwrap();
        // Issue #163: the long Markdown extension is discovered too.
        fs::write(dir.path().join("notes.markdown"), "# Notes").unwrap();

        // Create unsupported files
        fs::write(dir.path().join("data.xml"), "<root/>").unwrap();

        // Create nested supported file
        let src_dir = dir.path().join("src");
        fs::create_dir(&src_dir).unwrap();
        fs::write(src_dir.join("utils.ts"), "export {}").unwrap();

        let files = discover_files(repo_path, true).unwrap();

        assert_eq!(files.len(), 13);

        // Verify extensions are in supported list
        for path in files {
            let ext = path.extension().unwrap().to_str().unwrap();
            assert!(SUPPORTED_EXTENSIONS.contains(&ext));
        }
    }

    #[test]
    fn test_discover_files_with_gitignore() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        // Create .git directory to make WalkBuilder treat it as a repo
        fs::create_dir(dir.path().join(".git")).unwrap();

        // Create supported files
        fs::write(dir.path().join("tracked.java"), "public class Tracked {}").unwrap();
        fs::write(dir.path().join("ignored.java"), "public class Ignored {}").unwrap();

        // Create .gitignore
        fs::write(dir.path().join(".gitignore"), "ignored.java").unwrap();

        let files = discover_files(repo_path, true).unwrap();

        // Should only find tracked.java
        assert_eq!(files.len(), 1);
        assert!(files[0].to_str().unwrap().contains("tracked.java"));
    }

    /// Issue #188: a tree without a `.git` directory follows its own
    /// `.gitignore` files, nested ones included, and none from above it.
    #[test]
    fn test_discover_files_follows_gitignore_without_git() {
        let outer = tempdir().unwrap();
        if is_in_git_work_tree(outer.path()) {
            return;
        }
        fs::write(outer.path().join(".gitignore"), "*\n").unwrap();
        let root = outer.path().join("export");
        let write = |file: &str, content: &str| {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        };
        write(".gitignore", "secrets/\nLocal*.java\n!LocalKept.java\n");
        write("sub/.gitignore", "/out/\n");
        for file in [
            "src/App.java",
            "src/LocalKept.java",
            "src/LocalKeys.java",
            "secrets/Keys.java",
            "sub/Main.java",
            "sub/out/Gen.java",
            "out/Tool.java",
        ] {
            write(file, "class X {}");
        }

        let found = list_repo_relative(&root, false);

        assert_eq!(
            found,
            [
                "out/Tool.java",
                "src/App.java",
                "src/LocalKept.java",
                "sub/Main.java"
            ]
        );
        // The same tree inside a work tree follows the ignore files above it.
        fs::create_dir(outer.path().join(".git")).unwrap();
        assert!(list_repo_relative(&root, false).is_empty());
    }

    #[test]
    fn test_discover_files_empty() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        let files = discover_files(repo_path, true).unwrap();
        assert!(files.is_empty());
    }

    #[test]
    fn test_discover_files_config_excluded_by_default() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        // Create config extension files
        fs::write(dir.path().join("config.yaml"), "key: value").unwrap();
        fs::write(dir.path().join("settings.json"), r#"{"key":"value"}"#).unwrap();
        fs::write(dir.path().join("app.properties"), "key=value").unwrap();
        fs::write(dir.path().join("template.tpl"), "{{ .Values.x }}").unwrap();

        // Create core extension file
        fs::write(dir.path().join("Main.java"), "class Main {}").unwrap();

        // With include_config_files=false, only Main.java should be found
        let files = discover_files(repo_path, false).unwrap();
        assert_eq!(files.len(), 1, "Only core files should be discovered");
        assert!(files[0].to_str().unwrap().ends_with("Main.java"));

        // With include_config_files=true, all 5 should be found
        let files = discover_files(repo_path, true).unwrap();
        assert_eq!(
            files.len(),
            5,
            "All files should be discovered when flag is on"
        );
    }

    #[test]
    fn test_discover_files_build_system_json_always_included() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        // Create build-system files
        fs::write(dir.path().join("package.json"), r#"{"name":"test"}"#).unwrap();
        fs::write(dir.path().join("tsconfig.json"), "{}").unwrap();

        // Create generic JSON
        fs::write(dir.path().join("random.json"), r#"{"a":1}"#).unwrap();

        // Create core file
        fs::write(dir.path().join("Main.java"), "class Main {}").unwrap();

        // With include_config_files=false, package.json and tsconfig.json still included
        let files = discover_files(repo_path, false).unwrap();
        let filenames: Vec<&str> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert!(
            filenames.contains(&"package.json"),
            "package.json should always be included"
        );
        assert!(
            filenames.contains(&"tsconfig.json"),
            "tsconfig.json should always be included"
        );
        assert!(
            !filenames.contains(&"random.json"),
            "generic JSON should be excluded"
        );
        assert!(
            filenames.contains(&"Main.java"),
            "core file should be included"
        );

        // With include_config_files=true, all 4 should be found
        let files = discover_files(repo_path, true).unwrap();
        assert_eq!(files.len(), 4);
    }

    // ---- §11.2 / §12 B-1 discovery sync-guard tests (csproj + props) ----

    #[test]
    fn test_discover_files_csproj_always_indexed() {
        // `.csproj` is an extension entry, not a config-flag-gated one:
        // discovered even with include_config_files=false.
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        let src = dir.path().join("src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("App.csproj"), "<Project></Project>").unwrap();
        fs::write(
            dir.path().join("Directory.Packages.props"),
            "<Project></Project>",
        )
        .unwrap();
        fs::write(src.join("Program.cs"), "class Program {}").unwrap();

        let files = discover_files(repo_path, false).unwrap();
        let filenames: Vec<&str> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();

        assert!(
            filenames.contains(&"App.csproj"),
            "App.csproj should always be discovered, got {filenames:?}"
        );
        assert!(
            filenames.contains(&"Directory.Packages.props"),
            "Directory.Packages.props should always be discovered, got {filenames:?}"
        );
        assert!(
            filenames.contains(&"Program.cs"),
            "Program.cs should be discovered, got {filenames:?}"
        );
    }

    #[test]
    fn test_discover_files_csproj_and_props_in_both_extension_and_name_paths() {
        // Sync-guard: incremental re-indexing reads `SUPPORTED_EXTENSIONS`
        // (via `is_supported_file`); fresh discovery reads `CORE_EXTENSIONS`
        // (via the extension branch). Both must admit `.csproj`, and both
        // must admit `Directory.Packages.props`. If one table is updated
        // and the other isn't, this test fails.
        assert!(CORE_EXTENSIONS.contains(&"csproj"));
        assert!(SUPPORTED_EXTENSIONS.contains(&"csproj"));
        assert!(BUILD_SYSTEM_NAMES.contains(&"Directory.Packages.props"));
    }

    #[test]
    fn test_discover_files_props_not_swept_by_extension() {
        // `Some.props` (a non-canonical filename) must NOT be discovered:
        // only the exact name `Directory.Packages.props` matches the
        // filename branch. The `props` extension is in no table.
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();

        fs::write(dir.path().join("Some.props"), "<Project></Project>").unwrap();
        fs::write(
            dir.path().join("Directory.Packages.props"),
            "<Project></Project>",
        )
        .unwrap();
        fs::write(dir.path().join("Main.java"), "class Main {}").unwrap();

        let files = discover_files(repo_path, true).unwrap();
        let filenames: Vec<&str> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();

        assert!(
            !filenames.contains(&"Some.props"),
            "Some.props must NOT be discovered (props is not an extension, and \
             the name is not a build-system name), got {filenames:?}"
        );
        assert!(
            filenames.contains(&"Directory.Packages.props"),
            "exact filename match should win, got {filenames:?}"
        );
    }

    /// Issue #58: a symlink to a file outside the repository is not read.
    #[cfg(unix)]
    #[test]
    fn test_discover_files_skips_symlinks() {
        let outside = tempdir().unwrap();
        fs::write(outside.path().join("secret.py"), "def leaked(): pass").unwrap();
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();
        fs::write(dir.path().join("main.py"), "def inside(): pass").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.py"),
            dir.path().join("linked.py"),
        )
        .unwrap();
        std::os::unix::fs::symlink(dir.path().join("main.py"), dir.path().join("alias.py"))
            .unwrap();

        let files = discover_files(repo_path, true).unwrap();

        assert_eq!(files, vec![dir.path().join("main.py")]);
    }

    /// Issue #60: knot's own `.knot/` directory is never indexed, even with
    /// config files on, at the root or in a nested project.
    #[test]
    fn test_discover_files_skips_knot_state_dirs() {
        let dir = tempdir().unwrap();
        let repo_path = dir.path().to_str().unwrap();
        fs::write(dir.path().join("app.py"), "def load(): pass").unwrap();
        for state_dir in [
            dir.path().join(".knot"),
            dir.path().join("sub").join(".knot"),
        ] {
            fs::create_dir_all(state_dir.join("fastembed_cache")).unwrap();
            fs::write(state_dir.join("index_state.json"), "{}").unwrap();
            fs::write(
                state_dir.join("fastembed_cache").join("tokenizer.json"),
                "{}",
            )
            .unwrap();
        }

        let files = discover_files(repo_path, true).unwrap();

        assert_eq!(files, vec![dir.path().join("app.py")]);
    }
}
