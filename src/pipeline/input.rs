//! Stage 1 — Input: source file discovery.
//!
//! Uses the `ignore` crate to walk a directory tree while respecting
//! `.gitignore`, `.ignore`, and other standard ignore files, except those of
//! the directories above the tree.

use anyhow::Result;
use ignore::{DirEntry, WalkBuilder, gitignore::Gitignore};
use std::collections::{HashMap, HashSet};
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
    "gradle.properties",
    "libs.versions.toml",
];

/// Check whether an extension requires `--include-config-files` to be indexed.
pub(crate) fn is_config_extension(ext: &str) -> bool {
    CONFIG_EXTENSIONS.contains(&ext)
}

/// Whether `entry` is a `.knot/` directory: knot's own index state and model
/// cache, never repository content (issue #60).
fn is_knot_state_dir(entry: &DirEntry) -> bool {
    entry.file_type().is_some_and(|t| t.is_dir()) && entry.file_name() == STATE_DIR
}

/// The root of the git (or Jujutsu) work tree `dir` is in: the nearest
/// directory, `dir` or one above it, that holds the repository.
fn work_tree_root(dir: &Path) -> Option<&Path> {
    dir.ancestors()
        .find(|dir| dir.join(".git").exists() || dir.join(".jj").exists())
}

/// A walk from `start`, which is `repo` or a directory above it, that follows
/// the ignore files from `start` down. It reads `repo`, the directories below
/// it and those leading to it, no other.
fn walker(start: &Path, repo: &Path) -> WalkBuilder {
    let repo_depth = repo
        .strip_prefix(start)
        .map_or(0, |below| below.components().count());
    let repo = repo.to_path_buf();
    let mut walker = WalkBuilder::new(start);
    walker
        .hidden(false)
        .parents(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .filter_entry(move |entry| {
            if entry.depth() > repo_depth {
                !is_knot_state_dir(entry)
            } else {
                repo.starts_with(entry.path())
            }
        });
    walker
}

/// The regular files under `repo_path` that no ignore file leaves out, as
/// paths starting with `repo_path` as it was given.
///
/// The crate takes the `.ignore` files of all the directories above the start
/// of a walk, up to `/`, or of none. So the walk starts at the root of the
/// work tree, and takes none from above it (issue #295).
fn unignored_files(repo_path: &Path) -> impl Iterator<Item = PathBuf> {
    let repo = std::fs::canonicalize(repo_path).unwrap_or_else(|_| repo_path.to_path_buf());
    let root = work_tree_root(&repo);
    let mut walk = walker(root.unwrap_or(&repo), &repo)
        .require_git(root.is_some())
        .build();
    let reached = walk.by_ref().flatten().any(|entry| entry.path() == repo);
    let ignored = match root {
        Some(root) if !reached => files_of_ignored(&repo, root),
        _ => Vec::new(),
    };
    walk.flatten()
        // The entry's own type: a symlink is not a file, whatever it
        // points at.
        .filter(|entry| entry.file_type().is_some_and(|t| t.is_file()))
        .map(DirEntry::into_path)
        .chain(ignored)
        .filter_map(move |file| Some(repo_path.join(file.strip_prefix(&repo).ok()?)))
}

/// The files of `repo` when the walk from `root`, the root of its work tree,
/// does not reach it. As a rule its own repository ignores it, but someone
/// named it on purpose. The ignore files from `root` down still apply to what
/// it holds.
///
/// A walk of the crate from `repo` takes the `.gitignore` files up to `root`,
/// but the `.ignore` files up to `/`. So it only tells what git leaves, and
/// the `.ignore` files are read here. They have the last word, as in the
/// crate: they leave out more, or bring back what git ignores.
fn files_of_ignored(repo: &Path, root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut left_by_git: HashSet<PathBuf> = HashSet::new();
    let mut ignore_files: HashMap<PathBuf, Gitignore> = HashMap::new();
    let mut directories = vec![repo.to_path_buf()];
    while let Some(dir) = directories.pop() {
        // `repo`, or a directory that an `.ignore` file brings back.
        if !left_by_git.contains(&dir) {
            let walk = walker(&dir, &dir).parents(true).ignore(false).build();
            left_by_git.extend(walk.flatten().map(DirEntry::into_path));
        }
        for above in dir.ancestors().take_while(|above| above.starts_with(root)) {
            ignore_files
                .entry(above.to_path_buf())
                .or_insert_with(|| Gitignore::new(above.join(".ignore")).0);
        }
        for child in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let (path, Ok(kind)) = (child.path(), child.file_type()) else {
                continue;
            };
            let rule = dir
                .ancestors()
                .map_while(|above| ignore_files.get(above))
                .map(|rules| rules.matched(&path, kind.is_dir()))
                .find(|rule| !rule.is_none());
            let left = rule.map_or_else(|| left_by_git.contains(&path), |rule| rule.is_whitelist());
            if left && kind.is_file() {
                files.push(path);
            } else if left && kind.is_dir() && child.file_name() != STATE_DIR {
                directories.push(path);
            }
        }
    }
    files
}

/// Recursively discover all supported source files under `repo_path`.
///
/// Respects `.gitignore` and other ignore files found during traversal. In a
/// git work tree, those of the directories above `repo_path` apply too, up to
/// its root. A tree without git (a release tarball, a `git archive` export)
/// follows its own `.gitignore` files all the same (issue #188). No ignore
/// file above either tree counts, be it a `.gitignore` or an `.ignore` (issue
/// #295): it belongs to something else (a home directory's dotfiles). The
/// user's global gitignore applies everywhere. A `repo_path` that its own
/// repository ignores is listed all the same, by the rules that match its
/// files.
///
/// When `include_config_files` is `false`, configuration and K8s/Helm files
/// (`.yml`, `.yaml`, `.json`, `.properties`, `.tpl`) are excluded, except for
/// build-system files like `package.json` and `gradle.properties`.
///
/// Only regular files are returned: symlinks are never followed, so a link
/// to a file outside the repository cannot reach the index (issue #58), and
/// `.knot/` directories are skipped.
///
/// Returns paths starting with `repo_path` as given, sorted for deterministic
/// processing order.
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
    let mut files: Vec<PathBuf> = unignored_files(Path::new(repo_path))
        .filter_map(|path| {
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

                // Config extensions: only include when flag is set
                if is_config_extension(ext) && include_config_files {
                    return Some(path);
                }
            }

            // Match by filename: build-system files are always included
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
        if work_tree_root(&outer.path().canonicalize().unwrap()).is_some() {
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

    /// Writes `files`, each a path below `root` and its content.
    fn write_tree(root: &Path, files: &[(&str, &str)]) {
        for (file, content) in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
    }

    /// Issue #295: of the ignore files, those of a repository count and none
    /// above it, whatever tells its root: a `.git` directory, the `.git` file
    /// of a worktree or a submodule, or a `.jj` directory.
    #[test]
    fn test_ignore_files_above_a_work_tree_do_not_count() {
        for marker in ["repo/.git/HEAD", "repo/.git", "repo/.jj/repo/type"] {
            let outer = tempdir().unwrap();
            write_tree(
                outer.path(),
                &[
                    (".ignore", "lib/\n*.gen.py\n!local.py\n"),
                    (".gitignore", "main.py\n"),
                    (marker, ""),
                    ("repo/.gitignore", "local.py\n"),
                    ("repo/.ignore", "data/\n"),
                    ("repo/api.gen.py", ""),
                    ("repo/data/set.py", ""),
                    ("repo/lib/util.py", ""),
                    ("repo/local.py", ""),
                    ("repo/main.py", ""),
                ],
            );

            assert_eq!(
                list_repo_relative(&outer.path().join("repo"), false),
                ["api.gen.py", "lib/util.py", "main.py"],
                "{marker}"
            );
        }
    }

    /// Issue #295: a directory inside a work tree follows the ignore files
    /// from the root of the tree down to it, and none above that root.
    #[test]
    fn test_directory_of_a_work_tree_follows_the_ignore_files_from_its_root() {
        let outer = tempdir().unwrap();
        write_tree(
            outer.path(),
            &[
                (".ignore", "lib/\n"),
                (".gitignore", "*.py\n"),
                ("repo/.git/info/exclude", "local.py\n"),
                ("repo/.gitignore", "/services/app/out/\n*.gen.py\n"),
                ("repo/services/.ignore", "/app/data/\n"),
                ("repo/services/app/.gitignore", "!kept.gen.py\n"),
                ("repo/services/app/api.gen.py", ""),
                ("repo/services/app/data/set.py", ""),
                ("repo/services/app/kept.gen.py", ""),
                ("repo/services/app/lib/util.py", ""),
                ("repo/services/app/local.py", ""),
                ("repo/services/app/main.py", ""),
                ("repo/services/app/out/built.py", ""),
                ("repo/services/app2/main.py", ""),
            ],
        );

        assert_eq!(
            list_repo_relative(&outer.path().join("repo/services/app"), false),
            ["kept.gen.py", "lib/util.py", "main.py"]
        );
    }

    /// The walk from the root of a work tree reads none of the directories
    /// beside the one to list, so one that cannot be read gives no error.
    #[cfg(unix)]
    #[test]
    fn test_directories_beside_the_one_to_list_are_not_read() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempdir().unwrap();
        let root = root.path();
        write_tree(
            root,
            &[
                (".git/HEAD", ""),
                ("beside/main.py", ""),
                ("services/app/main.py", ""),
                ("services/beside/main.py", ""),
            ],
        );
        let set_mode = |mode: u32| {
            for dir in ["beside", "services/beside"] {
                fs::set_permissions(root.join(dir), fs::Permissions::from_mode(mode)).unwrap();
            }
        };

        set_mode(0o000);
        let walked: Vec<_> = walker(root, &root.join("services/app")).build().collect();
        set_mode(0o755);

        let walked: Vec<PathBuf> = walked
            .into_iter()
            .map(|entry| entry.unwrap().into_path())
            .collect();
        assert_eq!(
            walked,
            ["", "services", "services/app", "services/app/main.py"].map(|path| root.join(path))
        );
    }

    /// A directory its own repository ignores is listed all the same, being
    /// named on purpose. The ignore files from the root of the tree down
    /// apply to its files, and none above that root (issue #295).
    #[test]
    fn test_ignored_directory_is_listed_by_the_ignore_files_from_its_root() {
        let outer = tempdir().unwrap();
        write_tree(
            outer.path(),
            &[
                ("repo/.git/info/exclude", "local.py\n"),
                (
                    "repo/.gitignore",
                    "/scratch/\n*.gen.py\ndata/\nvendor/\n/scratch/lib/old.py\n",
                ),
                ("repo/.ignore", "!vendor/\n/scratch/tmp.py\nlegacy.py\n"),
                ("repo/scratch/.gitignore", "!kept.gen.py\n"),
                ("repo/scratch/.knot/state.py", ""),
                ("repo/scratch/api.gen.py", ""),
                ("repo/scratch/data/set.py", ""),
                ("repo/scratch/kept.gen.py", ""),
                ("repo/scratch/legacy.py", ""),
                ("repo/scratch/lib/old.py", ""),
                ("repo/scratch/lib/util.py", ""),
                ("repo/scratch/local.py", ""),
                ("repo/scratch/main.py", ""),
                ("repo/scratch/tmp.py", ""),
                // An `.ignore` file brings back what git ignores.
                ("repo/scratch/vendor/api.gen.py", ""),
                ("repo/scratch/vendor/dep.py", ""),
                // The rules of git stop at a nested repository.
                ("repo/scratch/clone/.git/HEAD", ""),
                ("repo/scratch/clone/api.gen.py", ""),
                ("repo/scratch/clone/legacy.py", ""),
            ],
        );
        let scratch = outer.path().join("repo/scratch");
        let listed = || {
            (
                list_repo_relative(&scratch, false),
                list_repo_relative(&scratch.join("lib"), false),
            )
        };

        let without = listed();
        assert_eq!(
            without.0,
            [
                "clone/api.gen.py",
                "kept.gen.py",
                "lib/util.py",
                "main.py",
                "vendor/dep.py"
            ]
        );
        assert_eq!(without.1, ["util.py"]);
        for rules in ["lib/\nutil.py\n", "*\n", "!*\n"] {
            fs::write(outer.path().join(".ignore"), rules).unwrap();
            assert_eq!(listed(), without, "with {rules:?} above the root");
        }
    }

    /// The paths start with the directory as it was given, be it relative,
    /// reached through a symlink or not in its shortest form.
    #[cfg(unix)]
    #[test]
    fn test_paths_start_with_the_directory_as_given() {
        let outer = tempdir().unwrap();
        let outer = outer.path().canonicalize().unwrap();
        write_tree(
            &outer,
            &[
                ("repo/.git/HEAD", ""),
                ("repo/.gitignore", "out/\n/ignored/\n"),
                ("repo/src/app/lib/util.py", ""),
                ("repo/src/app/main.py", ""),
                ("repo/src/app/out/built.py", ""),
                ("repo/ignored/lib/util.py", ""),
                ("repo/ignored/main.py", ""),
                ("repo/ignored/out/built.py", ""),
                ("root/.git/HEAD", ""),
                ("root/lib/util.py", ""),
                ("root/main.py", ""),
            ],
        );
        let up = "../".repeat(std::env::current_dir().unwrap().components().count() - 1);
        for dir in ["repo/src/app", "repo/ignored", "root"] {
            let real = outer.join(dir);
            let link = outer.join(format!("link-{}", dir.replace('/', "-")));
            std::os::unix::fs::symlink(&real, &link).unwrap();
            let above = outer.join(format!("above-{}", dir.replace('/', "-")));
            std::os::unix::fs::symlink(real.parent().unwrap(), &above).unwrap();
            let (real, link) = (real.display(), link.display());
            for given in [
                format!("{real}"),
                format!("{real}/"),
                format!("{real}/."),
                format!("{real}/lib/.."),
                format!("{link}"),
                format!("{link}/"),
                format!("{}/{}", above.display(), dir.rsplit('/').next().unwrap()),
                format!("{up}{}", real.to_string().trim_start_matches('/')),
            ] {
                let found = list_indexable_files(&given, false).unwrap();
                let expected: Vec<PathBuf> = ["lib/util.py", "main.py"]
                    .map(|file| Path::new(&given).join(file))
                    .into();
                // As text: two paths may be equal and written differently.
                assert_eq!(format!("{found:?}"), format!("{expected:?}"));
            }
        }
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

    /// Issues #309, #310: the files a Gradle build file takes its group and its
    /// libraries from are listed as other build files are, their namesakes with
    /// the configuration files or never.
    #[test]
    fn test_gradle_properties_and_catalogs_are_always_listed() {
        let root = tempdir().unwrap();
        write_tree(
            root.path(),
            &[
                ("core/gradle.properties", ""),
                ("gradle.properties", ""),
                ("gradle/libs.versions.toml", ""),
                ("gradle/tools.versions.toml", ""),
                ("gradle/wrapper/gradle-wrapper.properties", ""),
            ],
        );
        assert_eq!(
            list_repo_relative(root.path(), false),
            [
                "core/gradle.properties",
                "gradle/libs.versions.toml",
                "gradle.properties"
            ]
        );
        assert_eq!(
            list_repo_relative(root.path(), true),
            [
                "core/gradle.properties",
                "gradle/libs.versions.toml",
                "gradle/wrapper/gradle-wrapper.properties",
                "gradle.properties"
            ]
        );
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

    /// A directory below one called `.knot`, or called so itself, is listed
    /// when named, in a work tree as outside of one; the `.knot/` directories
    /// it holds are not.
    #[test]
    fn test_directory_below_a_knot_state_dir_is_listed() {
        let outer = tempdir().unwrap();
        write_tree(
            outer.path(),
            &[
                (".knot/clones/app/.knot/state.py", ""),
                (".knot/clones/app/main.py", ""),
            ],
        );
        for in_work_tree in [false, true] {
            if in_work_tree {
                fs::create_dir(outer.path().join(".git")).unwrap();
            }
            for (dir, expected) in [
                (".knot/clones/app", "main.py"),
                (".knot", "clones/app/main.py"),
            ] {
                assert_eq!(
                    list_repo_relative(&outer.path().join(dir), false),
                    [expected]
                );
            }
            assert!(list_repo_relative(outer.path(), false).is_empty());
        }
    }
}
