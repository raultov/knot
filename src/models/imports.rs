/// What follows, in the name a Python file knows by what one of its functions
/// imports, the one it has in that function, then each name of its path:
/// `open$app$db$open` after `from app.db import open`.
pub(crate) const OF_FUNCTION: &str = "$";

/// The path of names `path` with the name its first one is declared under, when
/// that is one a function imports: `open` for `open$app$db$open`.
pub(crate) fn as_declared(path: &str) -> &str {
    path.rsplit(OF_FUNCTION).next().unwrap_or(path)
}

/// The package and imports of one source file: what tells apart the types of
/// one name of several packages or namespaces (issue #45), and what a name of
/// a JavaScript, TypeScript or Python file stands for, whose FQNs hold no
/// module.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportScope {
    /// The file's `package`, or its file-scoped namespace, if any.
    pub package: Option<String>,
    /// Single-type imports: local name (the simple name, or the alias of a
    /// Kotlin `as` or a C# `using`) → imported FQN.
    pub imports: Vec<(String, String)>,
    /// Packages imported on demand (`import com.x.*`, `using Com.X;`), and
    /// the modules a Python file imports every name of.
    pub wildcards: Vec<String>,
    /// JavaScript and TypeScript: local name → the specifier of the module it
    /// is imported from (`./a.js`, `lodash`). Python: local name → the dotted
    /// path it stands for (`app.db`, `.models.Repo`). A name may appear more
    /// than once, and what a function of Python imports has one of its own
    /// (`Repo$$models$Repo`), which the parser writes where it is used.
    pub module_sources: Vec<(String, String)>,
    /// JavaScript and TypeScript: local name → what its module exports it as,
    /// for the names an import renames (`import { helper as h }`,
    /// `const { helper: h } = require(…)`), a default import (`default`) and
    /// the ones standing for the whole module (`*`).
    pub imported_names: Vec<(String, String)>,
    /// Java single static imports: member name → member FQN
    /// (`import static com.x.Paths.BASE`). Kept apart from `imports`, which
    /// name types.
    pub static_imports: Vec<(String, String)>,
    /// Types whose static members a Java or Groovy file imports on demand
    /// (`import static com.x.Paths.*`).
    pub static_wildcards: Vec<String>,
    /// What each `using static` of a C# file names, after the namespace it is
    /// written in, empty for none: `Qa.Orders.Setup::Topology.Helpers`,
    /// `::Com.X.Paths`. Which type that is depends on those that exist.
    pub static_usings: Vec<String>,
}

impl ImportScope {
    /// The modules a JavaScript or TypeScript file imports `local_name` from,
    /// and the paths it stands for in a Python one.
    pub fn module_sources_of<'a>(&'a self, local_name: &str) -> impl Iterator<Item = &'a str> {
        self.module_sources
            .iter()
            .filter(move |(local, _)| local == local_name)
            .map(|(_, specifier)| specifier.as_str())
    }

    /// Whether the file imports anything: a name it does not declare is then
    /// one of the language or of its platform, not one of a script loaded
    /// beside it.
    pub fn is_module(&self) -> bool {
        !self.module_sources.is_empty() || !self.wildcards.is_empty()
    }

    /// What the module exports `local_name` as, when it is another name.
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

    /// The FQN a single import binds `local_name` to: that of a type, or of
    /// the static member of one.
    pub fn imported_member(&self, local_name: &str) -> Option<&str> {
        self.imported(local_name)
            .or_else(|| self.statically_imported(local_name))
    }

    fn statically_imported(&self, name: &str) -> Option<&str> {
        self.static_imports
            .iter()
            .find(|(member, _)| member == name)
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
            .statically_imported(name)
            .and_then(|fqn| fqn.rsplit_once('.'))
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
