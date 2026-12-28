//! The modules of a repository a JavaScript or TypeScript specifier names.

use std::collections::{HashMap, HashSet};

/// Extensions a specifier may leave out, in the order they are tried. A
/// TypeScript file is also imported as `./a.js`, so the extension written is
/// replaced as well as added.
const MODULE_EXTENSIONS: [&str; 8] = ["js", "ts", "tsx", "jsx", "mjs", "cjs", "mts", "cts"];

/// The modules Node.js provides.
const NODE_MODULES: [&str; 37] = [
    "assert",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "domain",
    "events",
    "fs",
    "http",
    "http2",
    "https",
    "inspector",
    "module",
    "net",
    "os",
    "path",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "stream",
    "string_decoder",
    "timers",
    "tls",
    "tty",
    "url",
    "util",
    "vm",
    "worker_threads",
    "zlib",
];

/// What a module specifier names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Specified {
    /// These modules of the repository, by their paths without extension: one
    /// of them. None for a path no indexed file has.
    Modules(Vec<String>),
    /// A package the repository does not hold.
    Package,
    /// An alias or a package: the repository does not tell.
    Unknown,
}

fn without_module_extension(path: &str) -> &str {
    match path.rsplit_once('.') {
        Some((stem, extension))
            if MODULE_EXTENSIONS.contains(&extension)
                && !stem.is_empty()
                && !stem.ends_with('/') =>
        {
            stem
        }
        _ => path,
    }
}

/// Whether `specifier` names a module by its path from the importing file
/// (`./a.js`, `../lib`, `.`), unlike a package or a path alias.
fn is_relative_specifier(specifier: &str) -> bool {
    matches!(specifier, "." | "..") || specifier.starts_with("./") || specifier.starts_with("../")
}

/// The files the module at `path` may be, best first: the path as it is
/// written, then with each extension, then the index of its directory, or
/// where a package has it. An extension is added to the whole name, whose
/// dots are part of it: `user.service` is `user.service.ts`, never `user.ts`
/// (issue #232).
pub(crate) fn module_files(path: &str) -> Vec<String> {
    let with_extensions =
        |stem: &str| MODULE_EXTENSIONS.map(|extension| format!("{stem}.{extension}"));
    let mut files = Vec::new();
    let mut directory = String::new();
    if !path.is_empty() {
        files.push(path.to_string());
        files.extend(with_extensions(without_module_extension(path)));
        directory = format!("{path}/");
    }
    for index in ["index", "src/index", "lib/index"] {
        files.extend(with_extensions(&format!("{directory}{index}")));
    }
    files
}

/// The repo-relative path a relative specifier is written with, `None` for
/// one leaving the repository.
fn relative_path(importer: &str, specifier: &str) -> Option<String> {
    let mut segments: Vec<&str> = importer.split('/').collect();
    segments.pop();
    for segment in specifier.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            name => segments.push(name),
        }
    }
    Some(segments.join("/"))
}

/// The repo-relative path `specifier` names from `importer`, `None` for a
/// package, an alias or a path leaving the repository.
pub(crate) fn relative_module(importer: &str, specifier: &str) -> Option<String> {
    let is_relative = is_relative_specifier(specifier);
    is_relative.then(|| relative_path(importer, specifier))?
}

/// The name of the npm package a `BuildDependency` or a `ProjectIdentity`
/// declares: `npm:@acme/db:^1.0.0` → `@acme/db`.
fn npm_package(fqn: &str) -> Option<&str> {
    fqn.strip_prefix("npm:")?.split(':').next()
}

/// What the [`ParsedEntity::given_names`] of a dependency declared under
/// another name than its own start with, before `=` and that name.
///
/// [`ParsedEntity::given_names`]: crate::models::ParsedEntity::given_names
pub(crate) const IMPORTED_AS: &str = "alias";

/// The name that the files of a package import what a `BuildDependency` or a
/// `ProjectIdentity` declares by: that of the npm package, unless the manifest
/// gives it another one.
pub(crate) fn imported_package<'a>(fqn: &'a str, given_names: &'a [String]) -> Option<&'a str> {
    let alias = |given: &'a String| given.strip_prefix(IMPORTED_AS)?.strip_prefix('=');
    let package = npm_package(fqn)?;
    Some(given_names.iter().find_map(alias).unwrap_or(package))
}

/// What the [`ParsedEntity::given_names`] of a manifest start with: the path
/// after the name of the package follows, then `=` and the module it is. A
/// `*` stands for the same text in both (`entry/v2/*=./src/v2/*.ts`).
///
/// [`ParsedEntity::given_names`]: crate::models::ParsedEntity::given_names
pub(crate) const PACKAGE_ENTRY: &str = "entry";

/// An npm package the repository holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NpmPackage {
    pub(crate) name: String,
    pub(crate) directory: String,
    /// The paths after its name and the modules its manifest says they are,
    /// without extension: `("", "log/lib/logger")` for the package itself.
    /// These are often built from others, and so not indexed.
    entries: Vec<(String, String)>,
}

impl NpmPackage {
    /// The package whose `ProjectIdentity`, in the file `manifest`, has the
    /// FQN `fqn` and these `given_names`. `None` for another build system.
    pub(crate) fn of(fqn: &str, manifest: &str, given_names: &[String]) -> Option<Self> {
        let directory = manifest.rsplit_once('/');
        let entries = given_names.iter().filter_map(|given| {
            let (path, module) = given.strip_prefix(PACKAGE_ENTRY)?.split_once('=')?;
            let module = relative_path(manifest, module)?;
            let module = without_module_extension(&module).to_string();
            Some((path.trim_start_matches('/').to_string(), module))
        });
        Some(Self {
            name: npm_package(fqn)?.to_string(),
            directory: directory.map_or("", |(path, _)| path).to_string(),
            entries: entries.collect(),
        })
    }

    /// The modules `path` after the name of the package may be.
    fn modules_at(&self, path: &str) -> impl Iterator<Item = String> {
        self.entries.iter().filter_map(move |(written, module)| {
            let Some((before, after)) = written.split_once('*') else {
                return (written == path).then(|| module.clone());
            };
            let same = path.strip_prefix(before)?.strip_suffix(after)?;
            Some(module.replace('*', same))
        })
    }

    /// The paths after the name of the package that the module in `file` is
    /// imported with, as its manifest says.
    pub(crate) fn paths_of(&self, file: &str) -> impl Iterator<Item = String> {
        let path = without_module_extension(file);
        let index = path.strip_suffix("/index");
        self.entries.iter().filter_map(move |(written, module)| {
            let mut paths = [Some(path), index].into_iter().flatten();
            let Some((before, after)) = module.split_once('*') else {
                return paths.any(|path| path == module).then(|| written.clone());
            };
            let same = paths.find_map(|path| path.strip_prefix(before)?.strip_suffix(after))?;
            Some(written.replace('*', same))
        })
    }
}

/// The name of the package a specifier starts with, and the path after it:
/// `@scope/name/path` → `@scope/name`, `path`.
fn package_and_path(specifier: &str) -> (&str, &str) {
    let slashes = if specifier.starts_with('@') { 2 } else { 1 };
    match specifier.match_indices('/').nth(slashes - 1) {
        Some((slash, _)) => (&specifier[..slash], &specifier[slash + 1..]),
        None => (specifier, ""),
    }
}

/// The modules of a repository, and the packages it holds and depends on, to
/// tell what a specifier names that is no path from its file.
#[derive(Debug, Default)]
pub(crate) struct RepositoryModules {
    /// The paths of the modules and of the directories holding some.
    paths: HashSet<String>,
    /// The same, by their last segment.
    by_last_segment: HashMap<String, Vec<String>>,
    /// The packages it holds, by name.
    packages: HashMap<String, NpmPackage>,
    /// The packages the manifests declare as dependencies.
    dependencies: HashSet<String>,
}

impl RepositoryModules {
    /// The modules of `files`, repo-relative paths of any language, and of
    /// the `packages`.
    pub(crate) fn of<'a>(
        files: impl IntoIterator<Item = &'a str>,
        packages: impl IntoIterator<Item = NpmPackage>,
        dependencies: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let mut paths: HashSet<&str> = HashSet::new();
        for file in files {
            let stem = without_module_extension(file);
            if stem == file {
                continue;
            }
            paths.insert(stem);
            let mut path = stem.strip_suffix("/index").unwrap_or(stem);
            while paths.insert(path) || path == stem {
                match path.rsplit_once('/') {
                    Some((directory, _)) => path = directory,
                    None => break,
                }
            }
        }
        let mut by_last_segment: HashMap<String, Vec<String>> = HashMap::new();
        for path in &paths {
            let last = path.rsplit('/').next().unwrap_or(path);
            let named = by_last_segment.entry(last.to_string()).or_default();
            named.push(path.to_string());
        }
        for named in by_last_segment.values_mut() {
            named.sort_unstable();
        }
        Self {
            paths: paths.into_iter().map(str::to_string).collect(),
            by_last_segment,
            packages: packages
                .into_iter()
                .map(|package| (package.name.clone(), package))
                .collect(),
            dependencies: dependencies.into_iter().map(str::to_string).collect(),
        }
    }

    /// What `specifier` names in `importer`, a repo-relative file path.
    pub(crate) fn named(&self, importer: &str, specifier: &str) -> Specified {
        if is_relative_specifier(specifier) {
            let path = relative_path(importer, specifier);
            let path = path.map(|path| without_module_extension(&path).to_string());
            return Specified::Modules(path.into_iter().filter(|path| self.has(path)).collect());
        }
        // `node:fs`, `https://…`
        if specifier.contains(':') {
            return Specified::Package;
        }
        let (package, path) = package_and_path(specifier);
        if let Some(package) = self.packages.get(package) {
            return Specified::Modules(vec![self.module_of_package(package, path)]);
        }
        let types = format!("@types/{package}");
        if [package, types.as_str()]
            .iter()
            .any(|name| self.dependencies.contains(*name))
            || NODE_MODULES.contains(&package)
        {
            return Specified::Package;
        }
        // The alias of a directory (`@/db`, `~/db`, `#db`, `$lib/db`,
        // `@app/db`), or a path from one of the source roots (`src/db`).
        let first = specifier.split('/').next().unwrap_or(specifier);
        let after_first = specifier.split_once('/').map(|(_, path)| path);
        let is_alias = first.starts_with(['@', '~', '#', '$']) || first.is_empty();
        let candidates = [
            Some(specifier.trim_start_matches(['@', '~', '#', '$', '/'])),
            after_first.filter(|_| is_alias),
        ];
        for path in candidates.into_iter().flatten() {
            let path = without_module_extension(path);
            let modules = self.nearest_ending_with(path, importer);
            if !modules.is_empty() && !path.is_empty() {
                // A name alone is that of a package as well.
                return if is_alias || path.contains('/') {
                    Specified::Modules(modules)
                } else {
                    Specified::Unknown
                };
            }
        }
        if is_alias {
            Specified::Unknown
        } else {
            Specified::Package
        }
    }

    fn has(&self, path: &str) -> bool {
        path.is_empty() || self.paths.contains(path)
    }

    /// The module `path` of `package`: the one its manifest says, or one below
    /// it with that path. Its directory when none is found.
    fn module_of_package(&self, package: &NpmPackage, path: &str) -> String {
        let directory = package.directory.as_str();
        let path = without_module_extension(path.trim_end_matches('/'));
        if let Some(module) = package.modules_at(path).find(|module| self.has(module)) {
            return module;
        }
        if path.is_empty() {
            return directory.to_string();
        }
        self.ending_with(path)
            .filter(|module| is_below(directory, module))
            .min_by_key(|module| (module.split('/').count(), *module))
            .unwrap_or(directory)
            .to_string()
    }

    /// The modules whose path is `path` or ends with it.
    fn ending_with<'a>(&'a self, path: &'a str) -> impl Iterator<Item = &'a str> {
        let last = path.rsplit('/').next().unwrap_or(path);
        self.by_last_segment
            .get(last)
            .into_iter()
            .flatten()
            .map(String::as_str)
            .filter(move |module| {
                module
                    .strip_suffix(path)
                    .is_some_and(|before| before.is_empty() || before.ends_with('/'))
            })
    }

    /// Those of [`Self::ending_with`] that `importer` names by `path`, from a
    /// directory the repository does not tell: one around the importer, the
    /// outermost first, else the nearest one.
    fn nearest_ending_with(&self, path: &str, importer: &str) -> Vec<String> {
        let named = self.ending_with(path).map(|module| {
            let from = module.strip_suffix(path).unwrap_or(module);
            (from.trim_end_matches('/'), module)
        });
        let nearest = nearest(named, importer).into_iter();
        nearest.map(str::to_string).collect()
    }
}

/// Those of `named`, each what a path names from a directory (`""`, `src`),
/// whose directory is around `importer`, the outermost one, or else shares
/// the longest path with it: several projects of a repository may have a
/// module of one name, each its own.
pub(crate) fn nearest<'a, T>(
    named: impl IntoIterator<Item = (&'a str, T)>,
    importer: &str,
) -> Vec<T> {
    let distance = |from: &str| {
        let segments = from.split('/').filter(|segment| !segment.is_empty());
        let depth = segments.clone().count();
        let shared = segments
            .zip(importer.split('/'))
            .take_while(|(a, b)| a == b)
            .count();
        // Beside it, the deeper what both are in the nearer.
        let is_beside = !is_below(from, importer);
        (is_beside.then(|| usize::MAX - shared), depth)
    };
    let named: Vec<_> = named
        .into_iter()
        .map(|(from, named)| (distance(from), named))
        .collect();
    let least = named.iter().map(|(distance, _)| *distance).min();
    named
        .into_iter()
        .filter(|(distance, _)| Some(*distance) == least)
        .map(|(_, named)| named)
        .collect()
}

/// Whether `path` is `directory` or is in it.
pub(crate) fn is_below(directory: &str, path: &str) -> bool {
    directory.is_empty()
        || path
            .strip_prefix(directory)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, manifest: &str, given: &[&str]) -> NpmPackage {
        let given: Vec<String> = given.iter().map(|given| given.to_string()).collect();
        NpmPackage::of(&format!("npm:{name}"), manifest, &given).expect("an npm package")
    }

    #[test]
    fn a_dependency_is_imported_by_its_alias() {
        let of = |fqn: &'static str, given: &str| {
            let given = [given.to_string()];
            imported_package(fqn, &given).map(str::to_string)
        };
        let found = |name: &str| Some(name.to_string());
        assert_eq!(of("npm:@acme/kit:^1", "alias=kit"), found("kit"));
        assert_eq!(of("npm:@acme/kit:^1", ""), found("@acme/kit"));
        assert_eq!(of("npm:@acme/kit", "entry=a.js"), found("@acme/kit"));
        assert_eq!(of("cargo:kit:1", "alias=kit"), None);
    }

    #[test]
    fn a_specifier_names_a_module_of_the_repository_or_a_package() {
        let modules = RepositoryModules::of(
            [
                "src/db/index.ts",
                "src/db/pool.ts",
                "src/user.service.ts",
                "src/app/common/http.ts",
                "src/debug.ts",
                "src/fs.ts",
                "packages/core/src/session.ts",
                "packages/core/src/tool/session.ts",
                "packages/core/package.json",
                "packages/log/lib/logger.js",
                "packages/log/src/v2/parts/icon.tsx",
                "packages/log/src/old/icon.tsx",
                "packages/log/src/hooks/index.ts",
                "docs/react.md",
            ],
            [
                package(
                    "@qa/core",
                    "packages/core/package.json",
                    &["entry=dist/main.js"],
                ),
                package("qa", "package.json", &[]),
                package(
                    "@qa/log",
                    "packages/log/package.json",
                    &[
                        "entry=dist/main.js",
                        "entry=./lib/logger.js",
                        "entry/v2/*=./src/v2/parts/*.tsx",
                        "entry/v2/*=./src/v2/*",
                        "entry/use=./src/hooks/index.ts",
                    ],
                ),
            ],
            ["lodash", "@acme/db", "@types/estree", "debug"],
        );
        let module = |path: &str| Specified::Modules(vec![path.to_string()]);
        for (specifier, expected) in [
            ("./db", module("src/db")),
            ("./db/index.js", module("src/db/index")),
            ("./db/", module("src/db")),
            (
                "../packages/core/src/session",
                module("packages/core/src/session"),
            ),
            (".", module("src")),
            ("..", module("")),
            ("./missing", Specified::Modules(vec![])),
            ("../../db", Specified::Modules(vec![])),
            ("./style.css", Specified::Modules(vec![])),
            ("@/db", module("src/db")),
            ("~/db/pool", module("src/db/pool")),
            ("#db", module("src/db")),
            ("src/db/pool.js", module("src/db/pool")),
            ("app/common/http", module("src/app/common/http")),
            ("@/user.service", module("src/user.service")),
            ("$lib/app/common", module("src/app/common")),
            ("@app/common/http", module("src/app/common/http")),
            ("@db/pool", module("src/db/pool")),
            ("@/missing", Specified::Unknown),
            ("@app/missing", Specified::Unknown),
            ("@qa/core", module("packages/core")),
            ("@qa/log", module("packages/log/lib/logger")),
            ("@qa/log/v2/icon", module("packages/log/src/v2/parts/icon")),
            (
                "@qa/log/v2/parts/icon",
                module("packages/log/src/v2/parts/icon"),
            ),
            ("@qa/log/use", module("packages/log/src/hooks/index")),
            ("@qa/log/hooks", module("packages/log/src/hooks")),
            ("@qa/core/session", module("packages/core/src/session")),
            ("@qa/core/missing", module("packages/core")),
            ("qa/db/pool", module("src/db/pool")),
            ("@acme/db", Specified::Package),
            ("lodash", Specified::Package),
            ("lodash/db/pool", Specified::Package),
            ("estree", Specified::Package),
            ("debug", Specified::Package),
            ("fs", Specified::Package),
            ("fs/promises", Specified::Package),
            ("node:db", Specified::Package),
            ("react", Specified::Package),
            ("react/pool", Specified::Package),
            // A package, or `src/db` from a source root.
            ("db", Specified::Unknown),
        ] {
            assert_eq!(
                modules.named("src/main.ts", specifier),
                expected,
                "{specifier}"
            );
        }
    }

    /// Issue #232: an extension is added to the whole name, never put in the
    /// place of what follows its last dot.
    #[test]
    fn a_module_is_looked_up_under_its_whole_name() {
        let dotted = module_files("src/user.service");
        assert_eq!(
            dotted[..3],
            [
                "src/user.service",
                "src/user.service.js",
                "src/user.service.ts"
            ]
        );
        assert!(dotted.contains(&"src/user.service/index.ts".to_string()));
        assert!(
            dotted
                .iter()
                .all(|file| file.starts_with("src/user.service"))
        );
        assert_eq!(module_files("")[..2], ["index.js", "index.ts"]);
    }

    #[test]
    fn the_nearest_of_several_projects_is_named() {
        let named = [
            ("web/src", "web/src/db"),
            ("web/src/api", "web/src/api/db"),
            ("app/src", "app/src/db"),
        ];
        for (importer, expected) in [
            // Around it, the outermost: the root of an alias.
            ("web/src/api/users.ts", vec!["web/src/db"]),
            ("app/src/main.ts", vec!["app/src/db"]),
            // Beside it.
            ("app/test/main.ts", vec!["app/src/db"]),
            ("web/test/main.ts", vec!["web/src/db"]),
            ("tools/run.ts", vec!["web/src/db", "app/src/db"]),
        ] {
            assert_eq!(nearest(named, importer), expected, "{importer}");
        }
    }
}
