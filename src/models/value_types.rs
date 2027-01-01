//! What the files of a repository tell of the types of the values they
//! declare, as their entities record it for the files using these
//! ([`super::ParsedEntity::value_types`]).
//!
//! Each fact is a name, `=` and the type of the value it is, or the expression
//! giving that value, as its file writes it:
//!
//! - `log=Logger`, `getUsage()=Usage`: a member of a type, on that type;
//! - `all[]=Logger`: what the container `all` holds;
//! - `()=Usage`, `=Logger`: what a function returns, and what a constant is,
//!   on themselves; `=vcc:std` and `=vcc:directors::round_robin`, in VCL, the
//!   VMOD that an import is, and what an object is made from;
//! - `::db=Database`: a variable of a module that is no entity, on the first
//!   entity of the file, and `::Options.log=Logger` a member of a type that is
//!   none;
//! - `::eng::Engine=Motor`: another name of a type of C++;
//! - `@import Usage=com.x.Usage`: what the names of these types stand for in
//!   the file, on its first entity.

use std::collections::BTreeSet;

use super::ImportScope;

/// What the name of something the file declares starts with.
pub(crate) const OF_FILE: &str = "::";

const PACKAGE: &str = "@package ";
const IMPORT: &str = "@import ";
const WILDCARD: &str = "@wildcard ";
const STATIC: &str = "@static ";
const MODULE: &str = "@module ";
const EXPORTED: &str = "@exported ";

/// The name the type or the expression `told` starts with, which an import may
/// bring: `Usage`, `eng` for `eng::Motor`, `db` for `db.open()`.
pub(crate) fn root_of(told: &str) -> &str {
    let told = told.trim_start_matches(['-', '>', '<']);
    let end = |c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$'));
    told.split(end).next().unwrap_or(told)
}

/// The names a type of the JVM may tell its member `read` by. The property
/// `usage` of Kotlin or of Groovy is the `getUsage()` of Java, which a record
/// names `usage()` and Lombok makes from the field `usage`.
pub(crate) fn jvm_names_of(read: &str) -> Vec<String> {
    let with_case = |name: &str, change: fn(char) -> String| {
        let mut letters = name.chars();
        letters.next().map(|first| change(first) + letters.as_str())
    };
    let mut names = vec![read.to_string()];
    let Some(method) = read.strip_suffix("()") else {
        let getter = with_case(read, |c| c.to_uppercase().to_string());
        names.extend(getter.map(|name| format!("get{name}()")));
        return names;
    };
    let property = method.strip_prefix("get");
    let property = property.filter(|name| name.starts_with(char::is_uppercase));
    names.extend(property.and_then(|name| with_case(name, |c| c.to_lowercase().to_string())));
    names.push(method.to_string());
    names
}

/// The names other files read what `fact`, one of the entity `declaring`,
/// tells of by. None for an import.
pub(crate) fn names_told(fact: &str, declaring: &str, is_jvm: bool) -> Vec<String> {
    let Some((name, _)) = fact.split_once('=').filter(|_| !is_import(fact)) else {
        return Vec::new();
    };
    let name = name.trim_end_matches("[]");
    let read = name.rsplit(['.', ':']).next().unwrap_or(name);
    if matches!(read, "" | "()") {
        return vec![declaring.to_string()];
    }
    let names = if is_jvm {
        jvm_names_of(read)
    } else {
        vec![read.to_string()]
    };
    let names = names.iter().map(|name| name.trim_end_matches("()"));
    let names: BTreeSet<String> = names.map(str::to_string).collect();
    names.into_iter().collect()
}

/// What `scope` says of the names the `facts` start with.
pub(crate) fn imports_of(facts: &[String], scope: &ImportScope) -> Vec<String> {
    let told = facts.iter().filter_map(|fact| fact.split_once('='));
    let used: BTreeSet<&str> = told.map(|(_, told)| root_of(told)).collect();
    let mut imports: Vec<String> = Vec::new();
    imports.extend(scope.package.iter().map(|it| format!("{PACKAGE}{it}")));
    let named = [
        (IMPORT, &scope.imports),
        (MODULE, &scope.module_sources),
        (EXPORTED, &scope.imported_names),
    ];
    for (kind, names) in named {
        let used = names.iter().filter(|(name, _)| used.contains(&**name));
        imports.extend(used.map(|(name, path)| format!("{kind}{name}={path}")));
    }
    // A file importing anything declares a module.
    if let Some((name, path)) = scope.module_sources.first() {
        let import = format!("{MODULE}{name}={path}");
        if !imports.contains(&import) {
            imports.push(import);
        }
    }
    imports.extend(scope.wildcards.iter().map(|it| format!("{WILDCARD}{it}")));
    let used = scope.static_usings.iter();
    imports.extend(used.map(|it| format!("{STATIC}{it}")));
    imports
}

/// The imports [`imports_of`] recorded among `facts`.
pub(crate) fn scope_of(facts: &[String]) -> ImportScope {
    let mut scope = ImportScope::default();
    for fact in facts {
        if let Some(package) = fact.strip_prefix(PACKAGE) {
            scope.package = Some(package.to_string());
        } else if let Some(path) = fact.strip_prefix(WILDCARD) {
            scope.wildcards.push(path.to_string());
        } else if let Some(path) = fact.strip_prefix(STATIC) {
            scope.static_usings.push(path.to_string());
        } else if let Some((name, path)) = fact.split_once('=') {
            let named = |name: &str| (name.to_string(), path.to_string());
            if let Some(name) = name.strip_prefix(IMPORT) {
                scope.imports.push(named(name));
            } else if let Some(name) = name.strip_prefix(MODULE) {
                scope.module_sources.push(named(name));
            } else if let Some(name) = name.strip_prefix(EXPORTED) {
                scope.imported_names.push(named(name));
            }
        }
    }
    scope
}

/// Whether `fact` is one of [`imports_of`].
pub(crate) fn is_import(fact: &str) -> bool {
    fact.starts_with('@')
}

/// Those of the imports among `facts` that say what the name `root` stands
/// for.
pub(crate) fn imports_naming<'a>(
    facts: impl Iterator<Item = &'a str>,
    root: &str,
) -> BTreeSet<&'a str> {
    facts
        .filter(|fact| is_import(fact))
        .filter(|fact| match fact.split_once('=') {
            Some((name, _)) => name.rsplit(' ').next() == Some(root),
            None => true,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_what_an_expression_starts_with() {
        for (told, root) in [
            ("Usage", "Usage"),
            ("<motor_t>", "motor_t"),
            ("->eng::Motor", "eng"),
            ("db.open()", "db"),
            ("open()", "open"),
            ("<com.x.Pool>", "com"),
        ] {
            assert_eq!(root_of(told), root, "{told}");
        }
    }

    #[test]
    fn a_fact_is_read_by_the_name_of_its_member() {
        for (fact, is_jvm, names) in [
            ("log=Logger", false, &["log"][..]),
            ("all[][]=Logger", false, &["all"]),
            ("getUsage()=Usage", true, &["getUsage", "usage"]),
            ("usage=Usage", true, &["getUsage", "usage"]),
            ("getUsage()=Usage", false, &["getUsage"]),
            ("()=Usage", true, &["load"]),
            ("=Usage", false, &["load"]),
            ("()[]=Usage", false, &["load"]),
            ("::Options.log=Logger", false, &["log"]),
            ("::eng::Engine=Motor", false, &["Engine"]),
            ("@import Usage=qa.Usage", true, &[]),
        ] {
            assert_eq!(names_told(fact, "load", is_jvm), names, "{fact}");
        }
    }

    #[test]
    fn the_imports_a_type_needs_are_kept() {
        let pair = |name: &str, path: &str| (name.to_string(), path.to_string());
        let scope = ImportScope {
            package: Some("com.x".to_string()),
            imports: vec![pair("Usage", "com.y.Usage"), pair("Other", "com.y.Other")],
            wildcards: vec!["com.z".to_string()],
            static_usings: vec!["Qa::Topology.Helpers".to_string()],
            module_sources: vec![pair("a", "./a"), pair("Usage", "./usage")],
            imported_names: vec![pair("Usage", "default"), pair("a", "*")],
            ..ImportScope::default()
        };
        let facts = ["log=Usage".to_string(), "::db=open()".to_string()];
        let imports = imports_of(&facts, &scope);
        let kept = scope_of(&imports);
        assert_eq!(kept.package, scope.package);
        assert_eq!(kept.imports, scope.imports[..1]);
        assert_eq!(kept.wildcards, scope.wildcards);
        assert_eq!(kept.static_usings, scope.static_usings);
        assert_eq!(kept.imported_names, scope.imported_names[..1]);
        assert_eq!(kept.imported("Usage"), Some("com.y.Usage"));
        assert!(kept.is_module());
        let naming = imports_naming(imports.iter().map(String::as_str), "Usage");
        assert_eq!(naming.len(), 6, "{naming:?}");
    }
}
