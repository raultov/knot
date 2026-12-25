//! The files a relative JavaScript/TypeScript module specifier names, so a
//! receiverless call to an imported binding binds into the module it is
//! imported from (issue #140).

/// Extensions a specifier may leave out, in the order they are tried. A
/// TypeScript file is also imported as `./a.js`, so the extension written is
/// replaced as well as added.
const MODULE_EXTENSIONS: [&str; 8] = ["js", "ts", "tsx", "jsx", "mjs", "cjs", "mts", "cts"];

/// Where a candidate declaration lies relative to the modules a binding is
/// imported from, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ModuleMatch {
    /// In the module file itself (`./a.js` → `a.js`, `a.ts`; `./lib` →
    /// `lib.js`, `lib/index.js`).
    Declared,
    /// In a file under the directory of the module's name, which the module
    /// may re-export (`./lib` → `lib/impl.js`, through `lib/index.js`).
    Nested,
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
pub(crate) fn is_relative_specifier(specifier: &str) -> bool {
    matches!(specifier, "." | "..") || specifier.starts_with("./") || specifier.starts_with("../")
}

/// The repo-relative path, without its extension, that a relative specifier
/// names from `importer`, a repo-relative file path. `None` for a bare
/// specifier (a package, a path alias) or one leaving the repository.
pub(crate) fn relative_module_path(importer: &str, specifier: &str) -> Option<String> {
    let path = relative_path(importer, specifier)?;
    Some(without_module_extension(&path).to_string())
}

/// The files the module a relative specifier names from `importer` may be,
/// best first (see [`module_files`]).
pub(crate) fn relative_module_files(importer: &str, specifier: &str) -> Vec<String> {
    relative_path(importer, specifier)
        .map(|path| module_files(&path))
        .unwrap_or_default()
}

/// The files the module at `path` may be, best first: the path as it is
/// written, then with each extension, then the index of its directory. An
/// extension is added to the whole name, whose dots are part of it:
/// `user.service` is `user.service.ts`, never `user.ts` (issue #232).
fn module_files(path: &str) -> Vec<String> {
    let with_extensions =
        |stem: &str| MODULE_EXTENSIONS.map(|extension| format!("{stem}.{extension}"));
    if path.is_empty() {
        return with_extensions("index").to_vec();
    }
    let mut files = vec![path.to_string()];
    files.extend(with_extensions(without_module_extension(path)));
    files.extend(with_extensions(&format!("{path}/index")));
    files
}

/// The repo-relative path a relative specifier is written with.
fn relative_path(importer: &str, specifier: &str) -> Option<String> {
    if !is_relative_specifier(specifier) {
        return None;
    }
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

/// How `file` (repo-relative) relates to `module`, a path
/// [`relative_module_path`] returned; `None` when the module cannot hold a
/// declaration of `file`.
pub(crate) fn module_match(module: &str, file: &str) -> Option<ModuleMatch> {
    let stem = without_module_extension(file);
    let index = if module.is_empty() {
        "index".to_string()
    } else {
        format!("{module}/index")
    };
    if stem == module || stem == index {
        Some(ModuleMatch::Declared)
    } else if module.is_empty() || file.starts_with(&format!("{module}/")) {
        Some(ModuleMatch::Nested)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_specifiers_are_resolved_from_the_importer() {
        assert_eq!(
            relative_module_path("esm.js", "./a.js").as_deref(),
            Some("a")
        );
        assert_eq!(relative_module_path("esm.js", "./a").as_deref(), Some("a"));
        assert_eq!(
            relative_module_path("src/app/main.ts", "../lib/util.js").as_deref(),
            Some("src/lib/util")
        );
        assert_eq!(
            relative_module_path("src/main.ts", "./lib/").as_deref(),
            Some("src/lib")
        );
        assert_eq!(
            relative_module_path("src/main.ts", ".").as_deref(),
            Some("src")
        );
        assert_eq!(
            relative_module_path("src/main.ts", "..").as_deref(),
            Some("")
        );
        assert_eq!(
            relative_module_path("src/a.js", "./data.json").as_deref(),
            Some("src/data.json")
        );
        assert_eq!(
            relative_module_path("src/a.js", "./a.min").as_deref(),
            Some("src/a.min")
        );
    }

    /// Issue #232: an extension is added to the whole name, never put in the
    /// place of what follows its last dot.
    #[test]
    fn a_module_is_looked_up_under_its_whole_name() {
        let files = |specifier: &str| relative_module_files("src/main.ts", specifier);
        let dotted = files("./user.service");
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
        // A TypeScript file imported under the name it is compiled to.
        assert_eq!(files("./user.js")[..2], ["src/user.js", "src/user.js"]);
        assert_eq!(files("./user.js")[2], "src/user.ts");
        assert_eq!(files("..")[..2], ["index.js", "index.ts"]);
        assert!(files("lodash").is_empty());
    }

    #[test]
    fn bare_and_escaping_specifiers_name_no_file() {
        for specifier in [
            "lodash",
            "@scope/pkg",
            "@/utils/date",
            "~/x",
            "/abs/x.js",
            "",
        ] {
            assert_eq!(
                relative_module_path("src/a.js", specifier),
                None,
                "{specifier}"
            );
        }
        assert_eq!(relative_module_path("a.js", "../b.js"), None);
        assert_eq!(relative_module_path("src/a.js", "../../b.js"), None);
    }

    #[test]
    fn a_module_declares_its_file_and_nests_its_directory() {
        for file in [
            "a.js",
            "a.ts",
            "a.mjs",
            "a.cjs",
            "a.jsx",
            "a.tsx",
            "a/index.js",
        ] {
            assert_eq!(
                module_match("a", file),
                Some(ModuleMatch::Declared),
                "{file}"
            );
        }
        assert_eq!(module_match("a", "a/impl.js"), Some(ModuleMatch::Nested));
        assert_eq!(
            module_match("lib", "lib/deep/impl.ts"),
            Some(ModuleMatch::Nested)
        );
        for file in ["local.js", "zz.js", "ab.js", "a.d.ts", "b/a.js", "lib.js/x"] {
            assert_eq!(module_match("a", file), None, "{file}");
        }
        assert_eq!(module_match("", "index.js"), Some(ModuleMatch::Declared));
        assert_eq!(module_match("", "src/x.js"), Some(ModuleMatch::Nested));
        assert_eq!(
            module_match("src/a.min", "src/a.min.js"),
            Some(ModuleMatch::Declared)
        );
    }
}
