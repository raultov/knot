/// The package and imports of one source file. JVM call and type resolution
/// uses them to tell same-named types of different packages apart (issue #45);
/// JavaScript/TypeScript resolution uses the module bindings to prevent
/// receiverless calls from crossing module boundaries without an import.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportScope {
    /// The file's `package`, if any.
    pub package: Option<String>,
    /// Single-type imports: local name (the simple name, or a Kotlin `as`
    /// alias) → imported FQN.
    pub imports: Vec<(String, String)>,
    /// Packages imported on demand (`import com.x.*`).
    pub wildcards: Vec<String>,
    /// Local names imported by a JavaScript/TypeScript module, including
    /// CommonJS `require` aliases. Empty for JVM files.
    pub module_bindings: Vec<String>,
    /// Local name → the specifier of the module it is imported from
    /// (`./a.js`, `lodash`), for the bindings of `module_bindings` whose
    /// module is written out. A binding may appear more than once.
    pub module_sources: Vec<(String, String)>,
    /// Local name → the name its module exports it as, for the bindings an
    /// import renames (`import { helper as h }`,
    /// `const { helper: h } = require(…)`) and for a default import, exported
    /// as `default`.
    pub imported_names: Vec<(String, String)>,
    /// Java single static imports: member name → member FQN
    /// (`import static com.x.Paths.BASE`). Kept apart from `imports`, which
    /// name types.
    pub static_imports: Vec<(String, String)>,
    /// Types whose static members a Java file imports on demand
    /// (`import static com.x.Paths.*`).
    pub static_wildcards: Vec<String>,
}

impl ImportScope {
    /// The specifiers of the modules a JavaScript/TypeScript file imports
    /// `local_name` from.
    pub fn module_sources_of<'a>(&'a self, local_name: &str) -> impl Iterator<Item = &'a str> {
        self.module_sources
            .iter()
            .filter(move |(local, _)| local == local_name)
            .map(|(_, specifier)| specifier.as_str())
    }

    /// The name the module exports `local_name` as, when an import renames
    /// it.
    pub fn imported_name_of(&self, local_name: &str) -> Option<&str> {
        self.imported_names
            .iter()
            .find(|(local, _)| local == local_name)
            .map(|(_, original)| original.as_str())
    }

    /// The FQN a single-type import binds `local_name` to.
    pub fn imported(&self, local_name: &str) -> Option<&str> {
        self.imports
            .iter()
            .find(|(local, _)| local == local_name)
            .map(|(_, fqn)| fqn.as_str())
    }

    /// The FQNs an unqualified type `name` may denote without a single-type
    /// import, in precedence order: the file's own package, then each
    /// on-demand import.
    pub fn implicit_candidates<'a>(&'a self, name: &'a str) -> impl Iterator<Item = String> + 'a {
        let package = match &self.package {
            Some(package) => format!("{package}.{name}"),
            None => name.to_string(),
        };
        std::iter::once(package).chain(self.wildcards.iter().map(move |w| format!("{w}.{name}")))
    }

    /// The types a Java static member `name` may come from, in precedence
    /// order: the type of its single static import, else each type imported
    /// on demand.
    pub fn static_owners<'a>(&'a self, name: &str) -> Vec<&'a str> {
        let single = self
            .static_imports
            .iter()
            .find(|(member, _)| member == name)
            .and_then(|(_, fqn)| fqn.rsplit_once('.'))
            .map(|(owner, _)| owner);
        match single {
            Some(owner) => vec![owner],
            None => self.static_wildcards.iter().map(String::as_str).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_import_scope_precedence() {
        let scope = ImportScope {
            package: Some("com.app".to_string()),
            imports: vec![("BConfig".to_string(), "com.b.Config".to_string())],
            wildcards: vec!["com.c".to_string()],
            ..ImportScope::default()
        };
        assert_eq!(scope.imported("BConfig"), Some("com.b.Config"));
        assert_eq!(scope.imported("Config"), None);
        assert_eq!(
            scope.implicit_candidates("Config").collect::<Vec<_>>(),
            vec!["com.app.Config", "com.c.Config"]
        );
    }

    /// Issue #80: a single static import names the type of its member; any
    /// other name may come from each type imported on demand.
    #[test]
    fn test_static_owners() {
        let scope = ImportScope {
            static_imports: vec![("BASE".to_string(), "com.x.Paths.BASE".to_string())],
            static_wildcards: vec!["com.y.Routes".to_string(), "com.z.More".to_string()],
            ..ImportScope::default()
        };
        assert_eq!(scope.static_owners("BASE"), vec!["com.x.Paths"]);
        assert_eq!(
            scope.static_owners("ITEMS"),
            vec!["com.y.Routes", "com.z.More"]
        );
        assert!(ImportScope::default().static_owners("BASE").is_empty());
    }
}
