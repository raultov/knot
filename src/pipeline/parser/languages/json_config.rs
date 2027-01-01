use tracing::warn;

use crate::models::{EntityKind, ParsedEntity};
use crate::pipeline::ingest::{IMPORTED_AS, PACKAGE_ENTRY};
use crate::pipeline::parser::comments::comment_length;
use crate::pipeline::parser::key_path::KeyPath;
use crate::pipeline::parser::utils::truncate_string;

/// Maximum nesting depth for JSON tree walking.
const MAX_DEPTH: usize = 10;

pub(crate) fn extract_entities_json_config(
    source: &str,
    file_path: &str,
    repo_name: &str,
) -> Vec<ParsedEntity> {
    let mut entities = Vec::new();

    let value = match parse_json(source) {
        Ok(Some(value)) => value,
        Ok(None) => return entities,
        Err(error) => {
            warn!("Skipping {file_path}: {error}");
            return entities;
        }
    };

    // package.json is identified by filename, not by content: a
    // dependency-free library manifest must still yield the npm
    // ProjectIdentity that cross-repo linking matches against. A usable
    // `name` is still required — without it there is nothing to anchor the
    // identity on, so the file falls back to the generic config walk.
    let is_package_json = std::path::Path::new(file_path)
        .file_name()
        .and_then(|n| n.to_str())
        == Some("package.json")
        && value
            .as_object()
            .and_then(|o| o.get("name"))
            .and_then(|v| v.as_str())
            .is_some_and(|n| !n.is_empty());

    if is_package_json {
        extract_package_json(&value, file_path, repo_name, &mut entities);
    } else {
        walk_json(
            &KeyPath::default(),
            &value,
            0,
            file_path,
            repo_name,
            &mut entities,
        );
    }

    entities
}

/// What a JSON `source` holds, `None` when that is nothing but comments.
fn parse_json(source: &str) -> serde_json::Result<Option<serde_json::Value>> {
    if let Ok(value) = serde_json::from_str(source) {
        return Ok(Some(value));
    }
    let json = strict_json(source);
    if json.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_str(&json).map(Some)
}

/// `source` with its comments blanked, and the comma that ends a list or an
/// object: TypeScript reads a `tsconfig.json` with both (issue #315).
fn strict_json(source: &str) -> String {
    let mut json = String::with_capacity(source.len());
    // The comma that only spaces and comments follow so far.
    let mut comma = None;
    let mut rest = source;
    while let Some(first) = rest.chars().next() {
        let comment = comment_length(rest, false);
        let length = match comment {
            Some(length) => length,
            None if first == '"' => string_length(rest),
            None => first.len_utf8(),
        };
        let (text, after) = rest.split_at(length);
        rest = after;
        if comment.is_some() {
            let blank = |byte| if byte == b'\n' { '\n' } else { ' ' };
            json.extend(text.bytes().map(blank));
            continue;
        }
        if let Some(comma) = comma.filter(|_| matches!(first, ']' | '}')) {
            json.replace_range(comma..=comma, " ");
        }
        if !first.is_whitespace() {
            comma = (first == ',').then_some(json.len());
        }
        json.push_str(text);
    }
    json
}

/// The length of the string that `text` starts with, its quotes included.
fn string_length(text: &str) -> usize {
    let mut is_escaped = false;
    let end = text.char_indices().skip(1).find(|&(_, c)| {
        let is_end = c == '"' && !is_escaped;
        is_escaped = c == '\\' && !is_escaped;
        is_end
    });
    end.map_or(text.len(), |(quote, _)| quote + 1)
}

fn extract_package_json(
    value: &serde_json::Value,
    file_path: &str,
    repo_name: &str,
    entities: &mut Vec<ParsedEntity>,
) {
    let obj = match value.as_object() {
        Some(o) => o,
        None => return,
    };

    // Emit ProjectIdentity
    let package_name = obj
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let version = obj
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");

    let mut identity = ParsedEntity::new(
        package_name,
        EntityKind::ProjectIdentity,
        format!("npm:{}", package_name),
        Some(format!("version: {}, build_system: npm", version)),
        Some(format!("npm project identity: {}", package_name)),
        "json",
        file_path,
        1,
        1,
        None,
        repo_name,
    );
    identity.given_names = package_entries(obj);
    entities.push(identity);

    // Extract dependencies as BuildDependency
    let dep_sections = [
        ("dependencies", "scope: compile"),
        ("devDependencies", "scope: dev"),
        ("peerDependencies", "scope: peer"),
        ("optionalDependencies", "scope: optional"),
    ];

    for (section, scope) in &dep_sections {
        if let Some(deps) = obj.get(*section).and_then(|v| v.as_object()) {
            entities.extend(deps.iter().map(|(name, version)| {
                let version = version.as_str().unwrap_or("unknown");
                package_dependency((name, version), scope, file_path, repo_name)
            }));
        }
    }

    // Extract scripts as ConfigProperty
    if let Some(scripts) = obj.get("scripts").and_then(|v| v.as_object()) {
        for (script_name, script_cmd) in scripts {
            let cmd = script_cmd.as_str().unwrap_or("?");
            let name = script_name.as_str();
            let fqn = format!("{}:{}:scripts.{}", repo_name, file_path, script_name);

            let mut entity = ParsedEntity::new(
                name,
                EntityKind::ConfigProperty,
                fqn,
                Some(cmd.to_string()),
                Some(format!("npm script: {}", script_name)),
                "json",
                file_path,
                1,
                1,
                None,
                repo_name,
            );
            entity.embed_text = format!("scripts.{} = {}", script_name, cmd);
            entities.push(entity);
        }
    }

    // Walk remaining fields as ConfigProperty (skip already-handled top-level keys)
    let skip_keys: std::collections::HashSet<&str> = [
        "name",
        "version",
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
        "scripts",
    ]
    .iter()
    .copied()
    .collect();

    for (key, val) in obj {
        if skip_keys.contains(key.as_str()) {
            continue;
        }
        walk_json(
            &KeyPath::default().member(key),
            val,
            0,
            file_path,
            repo_name,
            entities,
        );
    }
}

/// The dependency a `package.json` declares under `name`, on the package its
/// `version` names when that is another one (issue #265).
fn package_dependency(
    (name, version): (&str, &str),
    scope: &str,
    file_path: &str,
    repo_name: &str,
) -> ParsedEntity {
    let (package, range) = aliased_package(version).unwrap_or((name, version));
    let alias = Some(name).filter(|name| *name != package);
    let signature = match alias {
        Some(alias) => format!("{scope}, alias: {alias}"),
        None => scope.to_string(),
    };
    let fqn = format!("npm:{package}:{range}");
    let mut dependency = ParsedEntity::new(
        &fqn,
        EntityKind::BuildDependency,
        &fqn,
        Some(signature),
        Some(format!("npm dependency: {fqn}")),
        "json",
        file_path,
        1,
        1,
        None,
        repo_name,
    );
    let given = alias.map(|alias| format!("{IMPORTED_AS}={alias}"));
    dependency.given_names = given.into_iter().collect();
    dependency
}

/// The package a dependency is on, and its range, when its `version` says so
/// (`npm:@acme/kit@^1.0.0`, `workspace:kit@*`): the name it is declared under is
/// an alias, that of no package it uses (issue #265). `None` for a range
/// (`^1.0.0`, and `npm:^1.0.0` or `npm:latest` of Yarn), a path or a URL.
fn aliased_package(version: &str) -> Option<(&str, &str)> {
    // What Yarn may write after `npm:` for a version as npm does for a package.
    const TAGS: [&str; 6] = ["alpha", "beta", "canary", "latest", "next", "rc"];
    let of_registry = version.strip_prefix("npm:");
    let target = of_registry.or_else(|| version.strip_prefix("workspace:"))?;
    let scope = usize::from(target.starts_with('@'));
    let (name, range) = match target[scope..].split_once('@') {
        Some((name, range)) => (&target[..scope + name.len()], range),
        None => (target, ""),
    };
    let is_name = !name.is_empty() && name.matches('/').count() == scope;
    let is_known = name.len() < target.len()
        || of_registry.is_some()
            && (scope == 1 || name.starts_with(char::is_alphabetic) && !TAGS.contains(&name));
    let range = Some(range).filter(|range| !range.is_empty());
    (is_name && is_known).then_some((name, range.unwrap_or("unknown")))
}

/// The modules `manifest`, a `package.json`, gives, each after the path it is
/// imported with ([`PACKAGE_ENTRY`]), sources first: `main` and `exports` often
/// name what a build makes of them.
fn package_entries(manifest: &serde_json::Map<String, serde_json::Value>) -> Vec<String> {
    use serde_json::Value;

    let field = |name: &&str| Some(("", manifest.get(*name)?));
    let mut left: Vec<(&str, &Value)> = ["source", "main", "module", "types", "exports"]
        .iter()
        .filter_map(field)
        .rev()
        .collect();
    let mut entries = Vec::new();
    while let Some((path, value)) = left.pop() {
        match value {
            Value::String(module) => {
                let entry = format!("{PACKAGE_ENTRY}{path}={module}");
                if !entries.contains(&entry) {
                    entries.push(entry);
                }
            }
            // By path (`"./db": …`) or by condition (`"import": …`).
            Value::Object(modules) => {
                left.extend(modules.iter().rev().map(|(name, module)| {
                    let path = name.strip_prefix('.').unwrap_or(path);
                    (path, module)
                }));
            }
            _ => {}
        }
    }
    entries
}

#[expect(
    clippy::too_many_arguments,
    reason = "function is verbose but correct — extraction deferred"
)]
fn walk_json(
    path: &KeyPath,
    value: &serde_json::Value,
    depth: usize,
    file_path: &str,
    repo_name: &str,
    entities: &mut Vec<ParsedEntity>,
) {
    if depth > MAX_DEPTH {
        return;
    }

    match value {
        serde_json::Value::Object(map) => {
            for (key, val) in map {
                let member = path.member(key);
                walk_json(&member, val, depth + 1, file_path, repo_name, entities);
            }
        }
        serde_json::Value::Array(arr) => {
            for (i, item) in arr.iter().enumerate() {
                walk_json(
                    &path.item(i),
                    item,
                    depth + 1,
                    file_path,
                    repo_name,
                    entities,
                );
            }
        }
        _ => {
            let val_str = json_value_to_string(value);
            let (prefix, name) = (path.as_str(), path.name());
            let fqn = format!("{}:{}:{}", repo_name, file_path, prefix);
            let signature = truncate_string(&val_str, 200);
            let docstring = format!("Config property: {} = {}", prefix, val_str);
            let embed_text = format!("{} = {}", prefix, val_str);

            let mut entity = ParsedEntity::new(
                name,
                EntityKind::ConfigProperty,
                fqn,
                Some(signature),
                Some(docstring),
                "json",
                file_path,
                1,
                1,
                None,
                repo_name,
            );
            entity.embed_text = embed_text;
            entities.push(entity);
        }
    }
}

fn json_value_to_string(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => "null".to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(_) | serde_json::Value::Object(_) => "[complex]".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_simple_config() {
        let source = r#"{"host": "localhost", "port": 8080, "debug": true}"#;
        let entities = extract_entities_json_config(source, "/app/config.json", "test-repo");

        let props: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ConfigProperty)
            .collect();
        assert_eq!(props.len(), 3);
        assert!(props.iter().any(|p| p.name == "host"));
        assert!(props.iter().any(|p| p.name == "port"));
        assert!(props.iter().any(|p| p.name == "debug"));
    }

    #[test]
    fn a_package_says_the_modules_it_is_imported_as() {
        for (manifest, expected) in [
            (r#""version": "1.0.0""#, vec![]),
            (r#""main": "lib/Logger""#, vec!["entry=lib/Logger"]),
            (
                r#""main": "dist/a.js", "source": "src/a.ts", "types": "dist/a.d.ts""#,
                vec!["entry=src/a.ts", "entry=dist/a.js", "entry=dist/a.d.ts"],
            ),
            (
                r#""exports": "./a.js", "main": "./a.js""#,
                vec!["entry=./a.js"],
            ),
            (
                r#""exports": { ".": { "import": { "default": "./a.ts" } }, "./b": "./b.ts" }"#,
                vec!["entry=./a.ts", "entry/b=./b.ts"],
            ),
            (
                r#""exports": { "./v2/*": { "types": "./types/*.d.ts", "default": "./v2/*.ts" } }"#,
                vec!["entry/v2/*=./v2/*.ts", "entry/v2/*=./types/*.d.ts"],
            ),
            (r#""main": 3, "exports": null"#, vec![]),
        ] {
            let source = format!("{{ \"name\": \"@qa/log\", {manifest} }}");
            let entities = extract_entities_json_config(&source, "log/package.json", "qa");
            let identity = entities
                .iter()
                .find(|e| e.kind == EntityKind::ProjectIdentity)
                .expect("the identity");
            assert_eq!(identity.given_names, expected, "{manifest}");
        }
    }

    #[test]
    fn test_parse_nested_config() {
        let source = r#"{
  "database": {
    "host": "localhost",
    "port": 5432
  }
}"#;
        let entities = extract_entities_json_config(source, "/app/db.json", "test-repo");

        let props: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ConfigProperty)
            .collect();
        assert_eq!(props.len(), 2);
        assert!(props.iter().any(|p| p.fqn.contains("database.host")));
        assert!(props.iter().any(|p| p.fqn.contains("database.port")));
    }

    #[test]
    fn test_parse_package_json_dependencies() {
        let source = r#"{
  "name": "my-app",
  "version": "1.0.0",
  "dependencies": {
    "express": "^4.18.0",
    "lodash": "4.17.21"
  },
  "devDependencies": {
    "jest": "29.0.0"
  },
  "scripts": {
    "start": "node index.js",
    "test": "jest"
  }
}"#;
        let entities = extract_entities_json_config(source, "package.json", "test-repo");

        // BuildDependency entities (3: express, lodash, jest)
        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 3);
        assert!(deps.iter().any(|d| d.name.contains("express")));
        assert!(deps.iter().any(|d| d.name.contains("lodash")));
        assert!(deps.iter().any(|d| d.name.contains("jest")));

        // dev-dependency should have scope: dev
        let jest_dep = deps.iter().find(|d| d.name.contains("jest")).unwrap();
        assert!(jest_dep.signature.as_ref().unwrap().contains("scope: dev"));

        // ConfigProperty entities for scripts
        let props: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ConfigProperty)
            .collect();
        assert!(props.iter().any(|p| p.name == "start"));
        assert!(props.iter().any(|p| p.name == "test"));
    }

    /// Issue #277: an optional dependency is one, not a property.
    #[test]
    fn every_section_of_dependencies_is_read() {
        let source = r#"{
  "name": "app",
  "dependencies": { "one": "1" },
  "devDependencies": { "two": "2" },
  "peerDependencies": { "three": "3" },
  "optionalDependencies": { "@qa/four": "^4.0.0", "kit": "npm:@qa/five@5" }
}"#;
        let entities = extract_entities_json_config(source, "package.json", "qa");
        let mut found: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .map(|e| (e.name.as_str(), e.signature.as_deref().unwrap()))
            .collect();
        found.sort();
        let expected = [
            ("npm:@qa/five:5", "scope: optional, alias: kit"),
            ("npm:@qa/four:^4.0.0", "scope: optional"),
            ("npm:one:1", "scope: compile"),
            ("npm:three:3", "scope: peer"),
            ("npm:two:2", "scope: dev"),
        ];
        assert_eq!(found, expected);
        let is_property = |e: &&ParsedEntity| e.kind == EntityKind::ConfigProperty;
        assert_eq!(entities.iter().filter(is_property).count(), 0);
    }

    #[test]
    fn a_version_may_name_another_package() {
        for (version, expected) in [
            ("npm:@acme/kit@^1.0.0", Some(("@acme/kit", "^1.0.0"))),
            ("npm:kit@1.x || 2.x", Some(("kit", "1.x || 2.x"))),
            ("npm:kit@next", Some(("kit", "next"))),
            ("npm:JSONStream@1.3.5", Some(("JSONStream", "1.3.5"))),
            ("npm:7zip-bin@5", Some(("7zip-bin", "5"))),
            ("npm:@acme/kit", Some(("@acme/kit", "unknown"))),
            ("npm:kit-es", Some(("kit-es", "unknown"))),
            ("npm:kit@", Some(("kit", "unknown"))),
            ("workspace:@acme/kit@*", Some(("@acme/kit", "*"))),
            ("workspace:kit@^", Some(("kit", "^"))),
            // A range of the package the name is of, as Yarn writes one.
            ("npm:^1.0.0", None),
            ("npm:4.17.21", None),
            ("npm:*", None),
            ("npm:>=1 <2", None),
            ("npm:latest", None),
            ("npm:", None),
            ("npm:@", None),
            ("workspace:*", None),
            ("workspace:^1.0.0", None),
            ("workspace:../kit", None),
            ("workspace:packages/kit", None),
            ("workspace:packages/@acme/kit", None),
            ("^1.0.0", None),
            ("latest", None),
            ("file:../kit", None),
            ("git+ssh://git@github.com/acme/kit.git", None),
            ("patch:kit@npm:4.17.21#./kit.patch", None),
            ("", None),
        ] {
            assert_eq!(aliased_package(version), expected, "{version}");
        }
    }

    /// Issue #265: a dependency is on the package its version names, and keeps
    /// the name the files of this one import it by.
    #[test]
    fn a_renamed_dependency_is_on_its_package() {
        let source = r#"{
  "name": "app",
  "dependencies": { "kit": "npm:@acme/ui-kit@^1.0.0", "same": "npm:same@2" },
  "devDependencies": { "kit-next": "workspace:@acme/ui-kit@*", "plain": "^3.0.0" }
}"#;
        let entities = extract_entities_json_config(source, "package.json", "qa");
        let mut found: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .map(|e| {
                assert_eq!(e.name, e.fqn);
                let signature = e.signature.as_deref().unwrap();
                (e.name.as_str(), signature, e.given_names.join(" "))
            })
            .collect();
        found.sort();
        let expected = [
            (
                "npm:@acme/ui-kit:*",
                "scope: dev, alias: kit-next",
                "alias=kit-next",
            ),
            (
                "npm:@acme/ui-kit:^1.0.0",
                "scope: compile, alias: kit",
                "alias=kit",
            ),
            ("npm:plain:^3.0.0", "scope: dev", ""),
            ("npm:same:2", "scope: compile", ""),
        ];
        assert_eq!(found, expected.map(|(n, s, g)| (n, s, g.to_string())));
    }

    #[test]
    fn test_parse_package_json_project_identity() {
        let source = r#"{
  "name": "@my-scope/my-app",
  "version": "2.0.0",
  "dependencies": {
    "express": "^4.0.0"
  }
}"#;
        let entities = extract_entities_json_config(source, "package.json", "test-repo");

        let identities: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ProjectIdentity)
            .collect();
        assert_eq!(identities.len(), 1);
        assert_eq!(identities[0].name, "@my-scope/my-app");
        assert_eq!(identities[0].fqn, "npm:@my-scope/my-app");
        assert!(
            identities[0]
                .signature
                .as_ref()
                .unwrap()
                .contains("build_system: npm")
        );
    }

    #[test]
    fn test_package_json_without_dependencies_emits_project_identity() {
        // D3 regression: a dependency-free library manifest must still yield
        // the npm ProjectIdentity that cross-repo linking matches against.
        // Detection is by filename, not by the presence of dependency keys.
        let source = r#"{
  "name": "@acme/ui-kit",
  "version": "1.0.0",
  "main": "index.js"
}"#;
        let entities = extract_entities_json_config(source, "package.json", "test-repo");

        let identities: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ProjectIdentity)
            .collect();
        assert_eq!(
            identities.len(),
            1,
            "dependency-free package.json must emit one ProjectIdentity"
        );
        assert_eq!(identities[0].name, "@acme/ui-kit");
        assert_eq!(identities[0].fqn, "npm:@acme/ui-kit");
        assert!(
            identities[0]
                .signature
                .as_ref()
                .unwrap()
                .contains("build_system: npm")
        );
    }

    #[test]
    fn test_non_package_json_named_file_is_not_treated_as_manifest() {
        // Exactly the same content at a non-manifest path must NOT get the
        // package.json special-casing (no ProjectIdentity emitted).
        let source = r#"{"name": "@acme/ui-kit", "version": "1.0.0"}"#;
        let entities = extract_entities_json_config(source, "/app/other.json", "test-repo");

        assert!(
            entities
                .iter()
                .all(|e| e.kind != EntityKind::ProjectIdentity),
            "a plain .json file is a generic config, not a package manifest"
        );
    }

    #[test]
    fn test_package_json_without_name_falls_back_to_config_walk() {
        // A package.json without a usable `name` cannot anchor an npm
        // identity, so it is treated as a generic config (no npm:unknown).
        let source = r#"{"version": "1.0.0"}"#;
        let entities = extract_entities_json_config(source, "package.json", "test-repo");

        assert!(
            entities
                .iter()
                .all(|e| e.kind != EntityKind::ProjectIdentity),
            "no ProjectIdentity should be synthesized for a nameless manifest"
        );
    }

    #[test]
    fn test_parse_tsconfig() {
        let source = r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "NodeNext",
    "strict": true
  }
}"#;
        let entities = extract_entities_json_config(source, "/app/tsconfig.json", "test-repo");

        let props: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ConfigProperty)
            .collect();
        assert_eq!(props.len(), 3);
        let target = props.iter().find(|p| p.name == "target").unwrap();
        assert!(target.fqn.contains("compilerOptions.target"));
        assert_eq!(target.signature.as_ref().unwrap(), "ES2022");
    }

    /// Issue #315: the comments and the commas that TypeScript accepts in a
    /// `tsconfig.json` are no part of what it holds.
    #[test]
    fn comments_and_trailing_commas_are_read_past() {
        for (source, expected) in [
            ("{ // one\n \"a\": 1 }", "a = 1"),
            ("/* é\n */ { \"a\": 1, /* two */ }", "a = 1"),
            ("{ \"a\": [1, 2,\n], }", "a[0] = 1, a[1] = 2"),
            ("{ \"a\": [1, // one,\n 2] }", "a[0] = 1, a[1] = 2"),
            // What looks like them in a string is text.
            (
                r#"{ "a": "http://b/*c*/,]", "d\"//": "\\", }"#,
                r#"a = http://b/*c*/,], d"// = \"#,
            ),
            // Nothing to read, as in an empty file.
            ("", ""),
            (" // none\n", ""),
            // No JSON even so.
            ("{ \"a\" 1 }", ""),
            ("{ \"a\": [1,,] }", ""),
            ("{ \"a\": \"", ""),
            ("{ /* never ends", ""),
        ] {
            let entities = extract_entities_json_config(source, "tsconfig.json", "qa");
            let settings = entities.iter().map(|e| {
                let key = e.fqn.strip_prefix("qa:tsconfig.json:").unwrap();
                format!("{key} = {}", e.signature.as_deref().unwrap())
            });
            let settings: Vec<String> = settings.collect();
            assert_eq!(settings.join(", "), expected, "{source}");
        }
        let error = parse_json("{\n/* a\nb */ \"c\" 1 }").unwrap_err();
        assert_eq!((error.line(), error.column()), (3, 10));
    }

    #[test]
    fn test_parse_empty_json() {
        let source = "{}";
        let entities = extract_entities_json_config(source, "/app/empty.json", "test-repo");
        assert!(entities.is_empty());
    }
}
