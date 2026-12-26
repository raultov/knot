//! The Python modules of a repository, by the dotted paths imports name them
//! with.

use std::collections::{HashMap, HashSet};

use super::module_paths::nearest;

/// The modules the files of a repository are. An absolute import starts at a
/// directory of `sys.path`, which the repository does not tell: a module is
/// known by every suffix of its path starting outside a package. In
/// `src/app/db.py` it is `app.db`, and `src.app.db` from the root; not `db`
/// when `src/app` holds an `__init__.py`.
#[derive(Debug, Default)]
pub(crate) struct PythonModules {
    /// Where each path starts and the file it names, `None` for a directory.
    named: HashMap<String, Vec<Named>>,
    /// The directories holding an `__init__.py`.
    packages: HashSet<String>,
    /// Those holding some module: the `__init__.py` of a package is often
    /// empty, and has no entity.
    directories: HashSet<String>,
}

#[derive(Debug)]
struct Named {
    /// The directory the path starts in.
    from: String,
    file: Option<String>,
}

fn is_python(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, extension)| matches!(extension, "py" | "pyi"))
}

/// The segments of the module the file at `path` is: `app/db.py` → `app`,
/// `db`; `app/__init__.py` → `app`.
fn module_segments(path: &str) -> Vec<&str> {
    let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
    let mut segments: Vec<&str> = stem.split('/').collect();
    if segments.last() == Some(&"__init__") {
        segments.pop();
    }
    segments
}

impl PythonModules {
    /// The modules of `files`, repo-relative paths of any language.
    pub(crate) fn of<'a>(files: impl IntoIterator<Item = &'a str>) -> Self {
        let mut files: Vec<&str> = files.into_iter().filter(|path| is_python(path)).collect();
        files.sort_unstable();
        files.dedup();
        let mut modules = Self::default();
        let mut directories: HashSet<Vec<&str>> = HashSet::new();
        for path in files {
            let segments = module_segments(path);
            let is_package = path.contains("__init__.");
            if is_package {
                modules.packages.insert(segments.join("/"));
            }
            for depth in 1..segments.len() {
                directories.insert(segments[..depth].to_vec());
            }
            modules.add(&segments, Some(path));
        }
        for directory in directories {
            let path = directory.join("/");
            if !modules.packages.contains(&path) {
                modules.add(&directory, None);
            }
            modules.directories.insert(path);
        }
        modules
    }

    /// Whether the directory `path` holds some module.
    pub(crate) fn is_directory(&self, path: &str) -> bool {
        self.directories.contains(path)
    }

    fn add(&mut self, segments: &[&str], file: Option<&str>) {
        for start in 0..segments.len() {
            let named = self.named.entry(segments[start..].join(".")).or_default();
            named.push(Named {
                from: segments[..start].join("/"),
                file: file.map(str::to_string),
            });
        }
    }

    /// The modules `path`, an absolute one, may name from `importer`, a
    /// repo-relative file path: the directory each is, and the file if it is
    /// one, a directory without `__init__.py` being none.
    pub(crate) fn named(&self, importer: &str, path: &str) -> Vec<(String, Option<&str>)> {
        let beside = importer
            .rsplit_once('/')
            .map_or("", |(directory, _)| directory);
        let visible = self
            .named
            .get(path)
            .into_iter()
            .flatten()
            .filter(|named| named.from == beside || !self.packages.contains(&named.from))
            .map(|named| (named.from.as_str(), named));
        nearest(visible, importer)
            .into_iter()
            .map(|named| {
                let path = path.replace('.', "/");
                let directory = if named.from.is_empty() {
                    path
                } else {
                    format!("{}/{path}", named.from)
                };
                (directory, named.file.as_deref())
            })
            .collect()
    }
}

/// The directory a relative path of `importer` starts at, and the rest of the
/// path: `..db.open` in `app/api/views.py` is `db.open` in `app`. `None` for
/// an absolute path, or one leaving the repository.
pub(crate) fn relative_start<'a>(importer: &str, path: &'a str) -> Option<(String, &'a str)> {
    let rest = path.trim_start_matches('.');
    let mut segments: Vec<&str> = importer.split('/').collect();
    for _ in 0..path.len() - rest.len() {
        segments.pop()?;
    }
    path.starts_with('.').then(|| (segments.join("/"), rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_module_is_known_by_the_paths_importing_it() {
        let modules = PythonModules::of([
            "src/app/__init__.py",
            "src/app/db.py",
            "src/app/json.py",
            "src/app/api/views.py",
            "tools/run.py",
            "web/time.js",
        ]);
        for (path, directory, file) in [
            ("app", "src/app", Some("src/app/__init__.py")),
            ("app.db", "src/app/db", Some("src/app/db.py")),
            ("src.app.db", "src/app/db", Some("src/app/db.py")),
            (
                "app.api.views",
                "src/app/api/views",
                Some("src/app/api/views.py"),
            ),
            ("run", "tools/run", Some("tools/run.py")),
            ("app.api", "src/app/api", None),
        ] {
            let expected = vec![(directory.to_string(), file)];
            assert_eq!(modules.named("main.py", path), expected, "{path}");
        }
        for path in [
            "json",
            "db",
            "api.views",
            "time",
            "app.d",
            "views.db",
            "",
            "app.db.open",
        ] {
            assert!(modules.named("main.py", path).is_empty(), "{path}");
        }
        // Beside it: the directory of a script is in its `sys.path`.
        assert_eq!(
            modules.named("src/app/run.py", "db"),
            [("src/app/db".to_string(), Some("src/app/db.py"))]
        );
    }

    /// Several services of a repository have a module `app.db` of their own.
    #[test]
    fn a_module_of_several_projects_is_that_of_the_importer() {
        let modules = PythonModules::of(["a/app/db.py", "b/app/db.py", "b/app/main.py"]);
        for (importer, files) in [
            ("a/app/main.py", vec!["a/app/db.py"]),
            ("b/tests/test_db.py", vec!["b/app/db.py"]),
            ("run.py", vec!["a/app/db.py", "b/app/db.py"]),
        ] {
            let named = modules.named(importer, "app.db");
            let found: Vec<&str> = named.iter().filter_map(|(_, file)| *file).collect();
            assert_eq!(found, files, "{importer}");
        }
    }

    #[test]
    fn a_relative_path_starts_at_the_package_of_its_file() {
        for (importer, path, start) in [
            ("app/api/views.py", "json.loads", None),
            (
                "app/api/views.py",
                ".forms.Form",
                Some(("app/api", "forms.Form")),
            ),
            ("app/api/views.py", "..db.open", Some(("app", "db.open"))),
            ("app/api/__init__.py", ".views", Some(("app/api", "views"))),
            ("app/api/views.py", ".", Some(("app/api", ""))),
            ("views.py", ".db", Some(("", "db"))),
            ("views.py", "..db", None),
        ] {
            let start = start.map(|(directory, rest)| (directory.to_string(), rest));
            assert_eq!(relative_start(importer, path), start, "{path}");
        }
    }
}
