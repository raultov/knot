//! The languages whose code calls each other by name.

/// A group of languages that call each other's declarations. A call binds
/// within one family: a Python `len(x)` never names the `len` of a Rust type
/// (issue #205). Rust and C also call each other, and Python and JavaScript
/// call Rust, through the functions a Rust file declares as foreign or
/// exports (`RustFileFacts::ffi_names`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LanguageFamily {
    JavaScript,
    Jvm,
    C,
    Rust,
    Python,
    CSharp,
    Varnish,
    /// Documentation, stylesheets, data and build manifests: no code calls
    /// what they declare.
    Data,
}

impl LanguageFamily {
    /// The languages a Rust file exports functions to, as its facts name
    /// them.
    pub(crate) const EXPORTED_TO: [(&'static str, Self); 3] = [
        ("c", Self::C),
        ("python", Self::Python),
        ("javascript", Self::JavaScript),
    ];

    /// The family of the functions calling what a Rust file exports to
    /// `language`.
    pub(crate) fn of_export(language: &str) -> Option<Self> {
        Self::EXPORTED_TO
            .iter()
            .find(|(name, _)| *name == language)
            .map(|(_, family)| *family)
    }

    /// Whether the FQN of a type leaves out the project declaring it, though it
    /// holds its package or its namespace: several projects of a repository may
    /// then have a type each of one FQN (issue #289).
    pub(crate) fn has_types_by_project(path: &str) -> bool {
        matches!(Self::of_file(path), Some(Self::Jvm | Self::CSharp))
    }

    /// The family of the file at `path`, `None` when its name tells none.
    pub fn of_file(path: &str) -> Option<Self> {
        let name = path.rsplit('/').next().unwrap_or(path);
        let Some((_, extension)) = name.rsplit_once('.') else {
            return (name == "Jenkinsfile").then_some(Self::Jvm);
        };
        Some(match extension {
            "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" | "html" | "htm" => {
                Self::JavaScript
            }
            "java" | "kt" | "kts" | "groovy" | "gradle" => Self::Jvm,
            "c" | "h" | "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" | "m" | "mm" => Self::C,
            "rs" => Self::Rust,
            "py" | "pyi" | "pyw" => Self::Python,
            "cs" => Self::CSharp,
            "vcl" | "vtc" | "vcc" => Self::Varnish,
            "md" | "markdown" | "css" | "scss" | "sass" | "json" | "yml" | "yaml"
            | "properties" | "tpl" | "toml" | "xml" | "csproj" | "props" => Self::Data,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every extension indexed belongs to a family: one without would let its
    /// entities be called from any language.
    #[test]
    fn every_supported_extension_has_a_family() {
        for extension in crate::pipeline::input::SUPPORTED_EXTENSIONS {
            let path = format!("src/a.b.{extension}");
            assert!(LanguageFamily::of_file(&path).is_some(), "{extension}");
        }
    }

    #[test]
    fn files_are_grouped_by_the_languages_calling_each_other() {
        for (a, b, same) in [
            ("a.ts", "lib/b.js", true),
            ("A.java", "b.kt", true),
            ("build.gradle", "ci/Jenkinsfile", true),
            ("a.c", "a.hpp", true),
            ("a.m", "a.h", true),
            ("a.vtc", "vmod.vcc", true),
            ("a.py", "lib.rs", false),
            ("a.ts", "docs/a.md", false),
        ] {
            let (a_family, b_family) = (LanguageFamily::of_file(a), LanguageFamily::of_file(b));
            assert_eq!(a_family == b_family, same, "{a} {b}");
        }
        assert_eq!(LanguageFamily::of_file("src/Makefile"), None);
        assert_eq!(LanguageFamily::of_file("v1.2/tool"), None);
    }
}
