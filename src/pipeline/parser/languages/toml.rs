use std::borrow::Cow;

use toml::{Table, Value};

use crate::models::{EntityKind, ParsedEntity};

/// The entities of a `Cargo.toml`. A dependency the package takes from its
/// workspace (`{ workspace = true }`) is declared by the manifest of that one:
/// this one, or else the one whose dependencies `workspace_of` gives, told the
/// directory the package says its workspace is in, if it does.
pub(crate) fn extract_entities_toml(
    source: &str,
    file_path: &str,
    repo_name: &str,
    workspace_of: &dyn Fn(Option<&str>) -> Option<Table>,
) -> Vec<ParsedEntity> {
    let mut entities = Vec::new();

    let value: toml::Value = match toml::from_str(source) {
        Ok(v) => v,
        Err(_) => return entities,
    };

    let table = match value {
        toml::Value::Table(t) => t,
        _ => return entities,
    };

    extract_cargo_package(&table, file_path, repo_name, &mut entities);

    // Extract dependencies from [dependencies], [dev-dependencies], [build-dependencies]
    let dep_sections = [
        ("dependencies", "scope: compile"),
        ("dev-dependencies", "scope: dev"),
        ("build-dependencies", "scope: build"),
    ];

    // Those of every target, then those of some alone, as in
    // [target.'cfg(unix)'.dependencies] (issue #276).
    let targets = table.get("target").and_then(Value::as_table);
    let of_targets = targets
        .into_iter()
        .flatten()
        .filter_map(|(target, table)| Some((Some(target), table.as_table()?)));
    let tables: Vec<_> = std::iter::once((None, &table)).chain(of_targets).collect();

    let mut workspace: Option<Table> = None;
    for (target, table_of_target) in tables {
        for (section, scope) in &dep_sections {
            let Some(deps) = table_of_target.get(*section).and_then(Value::as_table) else {
                continue;
            };
            let scope = match target {
                Some(target) => format!("{scope}, target: {target}"),
                None => scope.to_string(),
            };
            for (dep_name, dep_value) in deps {
                let mut dep_value = Cow::Borrowed(dep_value);
                if dep_value.get("workspace").and_then(Value::as_bool) == Some(true) {
                    let workspace = workspace
                        .get_or_insert_with(|| dependencies_of_workspace(&table, workspace_of));
                    if let Some(declared) = workspace.get(dep_name) {
                        dep_value = Cow::Owned(inherited(declared, &dep_value));
                    }
                }
                entities.extend(extract_dependency(
                    dep_name, &dep_value, &scope, file_path, repo_name,
                ));
            }
        }
    }

    extract_cargo_features(&table, file_path, repo_name, &mut entities);
    extract_workspace_members(&table, file_path, repo_name, &mut entities);

    entities
}

/// What the manifest `source` declares for the members of its workspace,
/// `None` when it is that of no workspace.
pub(crate) fn workspace_dependencies(source: &str) -> Option<Table> {
    declared_for_members(&toml::from_str(source).ok()?)
}

fn declared_for_members(manifest: &Table) -> Option<Table> {
    let workspace = manifest.get("workspace")?.as_table()?;
    let dependencies = workspace.get("dependencies").and_then(Value::as_table);
    Some(dependencies.cloned().unwrap_or_default())
}

/// What the package of `manifest` may take from its workspace.
fn dependencies_of_workspace(
    manifest: &Table,
    workspace_of: &dyn Fn(Option<&str>) -> Option<Table>,
) -> Table {
    let package = manifest.get("package");
    let directory = package.and_then(|package| package.get("workspace")?.as_str());
    declared_for_members(manifest)
        .or_else(|| workspace_of(directory))
        .unwrap_or_default()
}

/// A dependency as its workspace has it `declared`, with the features a
/// `member` adds to those.
fn inherited(declared: &Value, member: &Value) -> Value {
    let mut dependency = match declared {
        Value::Table(table) => table.clone(),
        version => Table::from_iter([("version".to_string(), version.clone())]),
    };
    let features = [declared, member].into_iter();
    let features = features.filter_map(|of| of.get("features")?.as_array());
    let features = features.flatten().cloned().collect();
    dependency.insert("features".to_string(), Value::Array(features));
    Value::Table(dependency)
}

fn extract_cargo_package(
    table: &toml::Table,
    file_path: &str,
    repo_name: &str,
    entities: &mut Vec<ParsedEntity>,
) {
    let Some(package) = table.get("package").and_then(|v| v.as_table()) else {
        return;
    };

    let name = package
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let version = package
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let edition = package
        .get("edition")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");

    let fqn = format!("cargo:{}:{}", name, version);

    entities.push(ParsedEntity::new(
        name,
        EntityKind::CargoPackage,
        &fqn,
        Some(format!("version: {}, edition: {}", version, edition)),
        Some(format!("Cargo package: {}", name)),
        "toml",
        file_path,
        1,
        1,
        None,
        repo_name,
    ));

    // Emit ProjectIdentity entity for cross-repo linking
    entities.push(ParsedEntity::new(
        name,
        EntityKind::ProjectIdentity,
        format!("cargo:{}", name),
        Some(format!("version: {}, build_system: cargo", version)),
        Some(format!("Cargo project identity: {}", name)),
        "toml",
        file_path,
        1,
        1,
        None,
        repo_name,
    ));
}

fn extract_cargo_features(
    table: &toml::Table,
    file_path: &str,
    repo_name: &str,
    entities: &mut Vec<ParsedEntity>,
) {
    let Some(features) = table.get("features").and_then(|v| v.as_table()) else {
        return;
    };

    for (feature_name, feature_value) in features {
        let enabled_features = match feature_value {
            toml::Value::Array(arr) => {
                let names: Vec<String> = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect();
                Some(names.join(", "))
            }
            _ => None,
        };

        entities.push(ParsedEntity::new(
            feature_name.as_str(),
            EntityKind::CargoFeature,
            format!("cargo:crate:feature:{}", feature_name),
            enabled_features.map(|ef| format!("enables: [{}]", ef)),
            Some(format!("Cargo feature: {}", feature_name)),
            "toml",
            file_path,
            1,
            1,
            None,
            repo_name,
        ));
    }
}

fn extract_workspace_members(
    table: &toml::Table,
    file_path: &str,
    repo_name: &str,
    entities: &mut Vec<ParsedEntity>,
) {
    let Some(workspace) = table.get("workspace").and_then(|v| v.as_table()) else {
        return;
    };
    let Some(members) = workspace.get("members").and_then(|v| v.as_array()) else {
        return;
    };

    for member in members {
        if let Some(member_path) = member.as_str() {
            entities.push(ParsedEntity::new(
                member_path,
                EntityKind::WorkspaceMember,
                format!("cargo:workspace:{}", member_path),
                None,
                Some(format!("Workspace member: {}", member_path)),
                "toml",
                file_path,
                1,
                1,
                None,
                repo_name,
            ));
        }
    }
}

/// The dependency `dep_name = dep_value`. One under another name than its own
/// (`net = { package = "qa-net" }`) is on the crate `package` names, never on
/// one called as it is here (issue #264).
fn extract_dependency(
    dep_name: &str,
    dep_value: &toml::Value,
    scope: &str,
    file_path: &str,
    repo_name: &str,
) -> Vec<ParsedEntity> {
    let mut entities = Vec::new();
    let mut version = String::new();
    let mut extra_sig = Vec::new();

    let package = dep_value.get("package").and_then(|val| val.as_str());
    let crate_name = package.unwrap_or(dep_name);
    if crate_name != dep_name {
        extra_sig.push(format!("alias: {}", dep_name));
    }

    match dep_value {
        // Simple: serde = "1.0"
        toml::Value::String(v) => {
            version = v.clone();
        }
        // Table: serde = { version = "1.0", features = ["derive"], git = "...", path = "..." }
        toml::Value::Table(t) => {
            if let Some(v) = t.get("version").and_then(|val| val.as_str()) {
                version = v.to_string();
            }
            if let Some(v) = t.get("git").and_then(|val| val.as_str()) {
                version = v.to_string();
                if let Some(branch) = t.get("branch").and_then(|val| val.as_str()) {
                    version.push_str(&format!(" (branch: {})", branch));
                }
            } else if let Some(v) = t.get("path").and_then(|val| val.as_str()) {
                version = format!("path: {}", v);
                extra_sig.push(format!("path: {}", v));
            }
            if let Some(features) = t.get("features").and_then(|val| val.as_array()) {
                let feature_list: Vec<String> = features
                    .iter()
                    .filter_map(|f| f.as_str().map(String::from))
                    .collect();
                if !feature_list.is_empty() {
                    extra_sig.push(format!("features: [{}]", feature_list.join(", ")));
                }
            }
            if version.is_empty() && !extra_sig.is_empty() {
                version = "unknown".to_string();
            }
        }
        _ => {
            version = "unknown".to_string();
        }
    }

    if version.is_empty() {
        version = "unknown".to_string();
    }

    let dep_version = version.clone();

    let name = format!("{}:{}", crate_name, dep_version);
    let fqn = format!("cargo:{}:{}", crate_name, version);

    let mut signature_parts = vec![scope.to_string()];
    signature_parts.extend(extra_sig);
    let signature = Some(signature_parts.join(", "));

    entities.push(ParsedEntity::new(
        &name,
        EntityKind::BuildDependency,
        &fqn,
        signature,
        Some(format!("Cargo dependency: {}", name)),
        "toml",
        file_path,
        1,
        1,
        None,
        repo_name,
    ));

    entities
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract(source: &str) -> Vec<ParsedEntity> {
        extract_entities_toml(source, "Cargo.toml", "test-repo", &|_| None)
    }

    #[test]
    fn test_extract_single_simple_dependency() {
        let source = r#"
[package]
name = "my-crate"
version = "0.1.0"
edition = "2024"

[dependencies]
serde = "1.0"
"#;

        let entities = extract(source);

        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].name, "serde:1.0");
        assert_eq!(deps[0].fqn, "cargo:serde:1.0");
        assert!(
            deps[0]
                .signature
                .as_ref()
                .unwrap()
                .contains("scope: compile")
        );
        assert!(
            deps[0]
                .docstring
                .as_ref()
                .unwrap()
                .contains("Cargo dependency")
        );
    }

    #[test]
    fn test_extract_table_dependency_with_features() {
        let source = r#"
[package]
name = "my-crate"
version = "0.1.0"
edition = "2024"

[dependencies]
serde = { version = "1.0", features = ["derive"] }
"#;

        let entities = extract(source);

        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].name, "serde:1.0");
        assert!(
            deps[0]
                .signature
                .as_ref()
                .unwrap()
                .contains("features: [derive]")
        );
        assert!(
            deps[0]
                .signature
                .as_ref()
                .unwrap()
                .contains("scope: compile")
        );
    }

    #[test]
    fn test_extract_git_dependency() {
        let source = r#"
[package]
name = "my-crate"
version = "0.1.0"
edition = "2024"

[dependencies]
my-lib = { git = "https://github.com/user/my-lib", branch = "main" }
"#;

        let entities = extract(source);

        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 1);
        assert!(deps[0].name.contains("my-lib:https://github.com"));
        assert!(deps[0].name.contains("(branch: main)"));
    }

    #[test]
    fn test_extract_path_dependency() {
        let source = r#"
[package]
name = "my-crate"
version = "0.1.0"
edition = "2024"

[dependencies]
my-lib = { path = "../my-lib" }
"#;

        let entities = extract(source);

        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 1);
        assert!(deps[0].name.contains("my-lib:path: ../my-lib"));
        assert!(
            deps[0]
                .signature
                .as_ref()
                .unwrap()
                .contains("path: ../my-lib")
        );
    }

    /// The name, the FQN and the signature of each dependency of `source`, a
    /// member of the workspace with these dependencies.
    fn dependencies(source: &str, workspace: Option<&str>) -> Vec<[String; 3]> {
        let workspace_of = |directory: Option<&str>| {
            assert_eq!(directory, None, "{source}");
            workspace_dependencies(workspace?)
        };
        extract_entities_toml(source, "app/Cargo.toml", "test-repo", &workspace_of)
            .into_iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .map(|e| [e.name, e.fqn, e.signature.unwrap_or_default()])
            .collect()
    }

    /// Issue #264: a renamed dependency is on the crate `package` names.
    #[test]
    fn a_renamed_dependency_is_on_its_package() {
        for (declared, expected) in [
            (
                r#"net = { package = "qa-net", version = "1" }"#,
                ["qa-net:1", "cargo:qa-net:1", "scope: compile, alias: net"],
            ),
            (
                r#"net = { version = "1", package = "net" }"#,
                ["net:1", "cargo:net:1", "scope: compile"],
            ),
            (
                r#"net = { package = "qa-net" }"#,
                [
                    "qa-net:unknown",
                    "cargo:qa-net:unknown",
                    "scope: compile, alias: net",
                ],
            ),
            (
                "net.package = \"qa-net\"\nnet.path = \"../net\"",
                [
                    "qa-net:path: ../net",
                    "cargo:qa-net:path: ../net",
                    "scope: compile, alias: net, path: ../net",
                ],
            ),
        ] {
            let found = dependencies(&format!("[dependencies]\n{declared}"), None);
            assert_eq!(found, [expected], "{declared}");
        }
    }

    /// Issue #264: a workspace names and renames the dependencies its members
    /// take from it.
    #[test]
    fn an_inherited_dependency_is_as_its_workspace_declares_it() {
        const WORKSPACE: &str = r#"
[workspace]
members = ["app"]
[workspace.dependencies]
serde = "1.0"
net = { package = "qa-net", version = "2", features = ["tls"] }
"#;
        const MEMBER: &str = r#"
[dependencies]
serde = { workspace = true }
net = { workspace = true, features = ["http"] }
gone.workspace = true
[dev-dependencies]
serde = { workspace = false, version = "0.9" }
"#;
        let expected = [
            ["serde:1.0", "cargo:serde:1.0", "scope: compile"],
            [
                "qa-net:2",
                "cargo:qa-net:2",
                "scope: compile, alias: net, features: [tls, http]",
            ],
            ["gone:unknown", "cargo:gone:unknown", "scope: compile"],
            ["serde:0.9", "cargo:serde:0.9", "scope: dev"],
        ];
        let sorted = |mut found: Vec<[String; 3]>| {
            found.sort();
            found
        };
        let expected = sorted(expected.map(|of| of.map(str::to_string)).to_vec());
        assert_eq!(sorted(dependencies(MEMBER, Some(WORKSPACE))), expected);
        // The package at the root of the workspace is one of its members.
        let root = format!("{WORKSPACE}{MEMBER}");
        assert_eq!(sorted(dependencies(&root, None)), expected);
        // That of another directory than one around the package.
        let named = "[package]\nname = \"app\"\nworkspace = \"../root\"\n\
                     [dependencies]\nnet.workspace = true";
        let workspace_of = |directory: Option<&str>| {
            assert_eq!(directory, Some("../root"));
            workspace_dependencies(WORKSPACE)
        };
        let entities = extract_entities_toml(named, "app/Cargo.toml", "test-repo", &workspace_of);
        assert!(entities.iter().any(|e| e.name == "qa-net:2"));
        assert_eq!(workspace_dependencies(MEMBER), None);
        assert_eq!(
            workspace_dependencies("[workspace]\nmembers = []"),
            Some(Table::new())
        );
    }

    /// Issue #276: a dependency of some targets alone is one of the package,
    /// renamed or taken from the workspace as any other.
    #[test]
    fn a_dependency_of_a_target_is_one_of_the_package() {
        const WORKSPACE: &str = r#"
[workspace.dependencies]
net = { package = "qa-net", version = "2" }
"#;
        const MEMBER: &str = r#"
[dependencies]
serde = "1.0"
[target.'cfg(unix)'.dependencies]
qa-unix = "1"
net.workspace = true
[target.'cfg(windows)'.dev-dependencies]
pipe = { package = "qa-pipe", version = "3" }
[target."cfg(any(unix, windows))".build-dependencies]
qa-build = { path = "../build" }
[target.x86_64-pc-windows-gnu.dependencies]
qa-gnu = "4"
[target.wasm32-unknown-unknown]
rustflags = []
"#;
        let mut found = dependencies(MEMBER, Some(WORKSPACE));
        found.sort();
        let expected = [
            [
                "qa-build:path: ../build",
                "cargo:qa-build:path: ../build",
                "scope: build, target: cfg(any(unix, windows)), path: ../build",
            ],
            [
                "qa-gnu:4",
                "cargo:qa-gnu:4",
                "scope: compile, target: x86_64-pc-windows-gnu",
            ],
            [
                "qa-net:2",
                "cargo:qa-net:2",
                "scope: compile, target: cfg(unix), alias: net",
            ],
            [
                "qa-pipe:3",
                "cargo:qa-pipe:3",
                "scope: dev, target: cfg(windows), alias: pipe",
            ],
            [
                "qa-unix:1",
                "cargo:qa-unix:1",
                "scope: compile, target: cfg(unix)",
            ],
            ["serde:1.0", "cargo:serde:1.0", "scope: compile"],
        ];
        assert_eq!(found, expected);
        // Neither is a table of another shape.
        assert!(dependencies("target = 'x'\n", None).is_empty());
        assert!(dependencies("[target]\ndependencies = 'x'\n", None).is_empty());
    }

    #[test]
    fn test_extract_dev_and_build_dependencies() {
        let source = r#"
[package]
name = "my-crate"
version = "0.1.0"
edition = "2024"

[dependencies]
serde = "1.0"

[dev-dependencies]
criterion = "0.4"

[build-dependencies]
cc = "1.0"
"#;

        let entities = extract(source);

        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 3);

        let compile_dep = deps.iter().find(|d| d.name == "serde:1.0").unwrap();
        assert!(
            compile_dep
                .signature
                .as_ref()
                .unwrap()
                .contains("scope: compile")
        );

        let dev_dep = deps.iter().find(|d| d.name == "criterion:0.4").unwrap();
        assert!(dev_dep.signature.as_ref().unwrap().contains("scope: dev"));

        let build_dep = deps.iter().find(|d| d.name == "cc:1.0").unwrap();
        assert!(
            build_dep
                .signature
                .as_ref()
                .unwrap()
                .contains("scope: build")
        );
    }

    #[test]
    fn test_extract_package_metadata() {
        let source = r#"
[package]
name = "my-awesome-crate"
version = "2.0.0"
edition = "2024"
description = "A test crate"
"#;

        let entities = extract(source);

        let packages: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::CargoPackage)
            .collect();
        assert_eq!(packages.len(), 1);
        assert_eq!(packages[0].name, "my-awesome-crate");
        assert_eq!(packages[0].fqn, "cargo:my-awesome-crate:2.0.0");
        assert!(
            packages[0]
                .signature
                .as_ref()
                .unwrap()
                .contains("version: 2.0.0")
        );
        assert!(
            packages[0]
                .signature
                .as_ref()
                .unwrap()
                .contains("edition: 2024")
        );

        let identities: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ProjectIdentity)
            .collect();
        assert_eq!(identities.len(), 1);
        assert_eq!(identities[0].name, "my-awesome-crate");
        assert_eq!(identities[0].fqn, "cargo:my-awesome-crate");
        assert!(
            identities[0]
                .signature
                .as_ref()
                .unwrap()
                .contains("build_system: cargo")
        );
    }

    #[test]
    fn test_extract_features_section() {
        let source = r#"
[package]
name = "my-crate"
version = "0.1.0"
edition = "2024"

[features]
default = ["std", "derive"]
serde = ["serde/std"]
"#;

        let entities = extract(source);

        let features: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::CargoFeature)
            .collect();
        assert_eq!(features.len(), 2);

        let default_feat = features.iter().find(|f| f.name == "default").unwrap();
        assert_eq!(default_feat.fqn, "cargo:crate:feature:default");
        assert!(
            default_feat
                .signature
                .as_ref()
                .unwrap()
                .contains("enables: [std, derive]")
        );

        let serde_feat = features.iter().find(|f| f.name == "serde").unwrap();
        assert_eq!(serde_feat.fqn, "cargo:crate:feature:serde");
    }

    #[test]
    fn test_extract_workspace_members() {
        let source = r#"
[package]
name = "my-workspace"
version = "0.1.0"
edition = "2024"

[workspace]
members = ["crate-a", "crate-b", "lib/crate-c"]
"#;

        let entities = extract(source);

        let members: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::WorkspaceMember)
            .collect();
        assert_eq!(members.len(), 3);
        assert_eq!(members[0].name, "crate-a");
        assert_eq!(members[0].fqn, "cargo:workspace:crate-a");
        assert_eq!(members[1].name, "crate-b");
        assert_eq!(members[2].name, "lib/crate-c");
    }
}
