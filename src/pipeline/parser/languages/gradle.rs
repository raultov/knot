pub(crate) mod catalog;

use super::groovy::{string_set, without_comments};
use crate::models::{EntityKind, ParsedEntity};
use crate::pipeline::parser::utils::leading_string_literal;

/// What the files around a build file tell of its project, and of the names it
/// takes from them.
pub(crate) trait Around {
    /// The name of the project at the root of the repository. Asked only for
    /// the build file there: that of any other project is its directory.
    fn root_project(&self) -> Option<String> {
        None
    }

    /// What the build files above give their subprojects as `key`, the `group`
    /// or the `version`, the nearest first ([`set_for_subprojects`]).
    fn set_above(&self, _key: &str) -> Option<String> {
        None
    }

    /// What the `gradle.properties` files of the project set `key` to.
    fn property(&self, _key: &str) -> Option<String> {
        None
    }

    /// The libraries that `accessor`, a path of names (`libs.nacos.client`,
    /// `libs.bundles.web`), stands for in a version catalog, each as
    /// `<group>:<artifact>[:<version>]`. None when it is no such thing.
    fn libraries(&self, _accessor: &str) -> Vec<String> {
        Vec::new()
    }

    /// The id of the plugin that `accessor` (`libs.plugins.kotlin.jvm`) stands
    /// for in a version catalog.
    fn plugin(&self, _accessor: &str) -> Option<String> {
        None
    }
}

/// The entities of a Gradle build file. Its project is named after the
/// file's directory or, at the repository root, as the files `around` it tell.
/// The group and the version are those it sets, else those the build files
/// above give it, else those of `gradle.properties`. What a comment holds
/// declares nothing, whether it spans several lines or not (issue #263).
pub(crate) fn extract_entities_gradle(
    source: &str,
    file_path: &str,
    repo_name: &str,
    around: &dyn Around,
) -> Vec<ParsedEntity> {
    let mut entities = Vec::new();
    let code = without_comments(source);

    let set = |key| set_for_project(&code, key, around).unwrap_or_else(|| "unknown".to_string());
    let (group_id, version) = (set("group"), set("version"));
    let artifact_id = extract_gradle_artifact_name(file_path)
        .or_else(|| around.root_project())
        .unwrap_or_else(|| "unknown".to_string());

    let fqn = format!("gradle:{}:{}", group_id, artifact_id);
    entities.push(ParsedEntity::new(
        format!("{}:{}", group_id, artifact_id),
        EntityKind::ProjectIdentity,
        &fqn,
        Some(format!("version: {}, build_system: gradle", version)),
        Some(format!(
            "Gradle project identity: {}:{}",
            group_id, artifact_id
        )),
        "gradle",
        file_path,
        1,
        1,
        None,
        repo_name,
    ));

    for (line_idx, (line, code)) in source.lines().zip(code.lines()).enumerate() {
        let line_num = line_idx + 1;
        let trimmed = line.trim();
        let code = code.trim();

        if code.is_empty() {
            continue;
        }

        let dependencies = extract_gradle_dependencies(code, around);
        if !dependencies.is_empty() {
            entities.extend(dependencies.iter().map(|dep| {
                ParsedEntity::new(
                    dep,
                    EntityKind::BuildDependency,
                    dep,
                    None,
                    Some(trimmed.to_string()),
                    "gradle",
                    file_path,
                    line_num,
                    line_num,
                    None,
                    repo_name,
                )
            }));
            continue;
        }

        if let Some(plugin) = try_extract_gradle_plugin(code, around) {
            entities.push(ParsedEntity::new(
                &plugin,
                EntityKind::BuildPlugin,
                &plugin,
                None,
                Some(trimmed.to_string()),
                "gradle",
                file_path,
                line_num,
                line_num,
                None,
                repo_name,
            ));
            continue;
        }

        if let Some(task) = try_extract_gradle_task(code) {
            entities.push(ParsedEntity::new(
                &task,
                EntityKind::BuildTask,
                &task,
                None,
                Some(trimmed.to_string()),
                "gradle",
                file_path,
                line_num,
                line_num,
                None,
                repo_name,
            ));
            continue;
        }
    }

    entities
}

/// The `key`, `group` or `version`, of the project of `source`: what it sets,
/// what the files `around` give it, or else what it sets for its subprojects. A
/// block may set one of its own, as that of a task does, wherever it is in the
/// file (issue #273).
fn set_for_project(source: &str, key: &str, around: &dyn Around) -> Option<String> {
    string_set(source, key, None, is_of_project)
        .or_else(|| around.set_above(key))
        .or_else(|| around.property(key))
        .or_else(|| string_set(source, key, None, is_of_projects))
}

/// Whether the project of a build file is what its blocks of that name are of.
fn is_of_project(block: &str) -> bool {
    matches!(block, "allprojects" | "if" | "else" | "try")
}

/// The same for the project or its subprojects.
fn is_of_projects(block: &str) -> bool {
    is_of_project(block) || block == "subprojects"
}

/// The `key`, `group` or `version`, a build file gives the subprojects of its
/// project: in `subprojects`, or else in `allprojects`. One that it sets in
/// neither is of its project alone (issue #296).
pub(crate) fn set_for_subprojects(source: &str, key: &str) -> Option<String> {
    ["subprojects", "allprojects"]
        .into_iter()
        .find_map(|block| string_set(source, key, Some(block), is_of_projects))
}

/// The settings files that may name the root project of the build, relative
/// to its directory.
pub(crate) const SETTINGS_FILES: &[&str] = &["settings.gradle", "settings.gradle.kts"];

/// The `rootProject.name` a settings file sets, unless it is computed.
pub(crate) fn root_project_name(settings: &str) -> Option<String> {
    without_comments(settings)
        .lines()
        .filter_map(|line| line.trim().strip_prefix("rootProject.name"))
        .find_map(|rest| leading_string_literal(rest.trim_start_matches([' ', '='])))
        .filter(|name| !name.is_empty() && !name.contains('$'))
}

fn extract_gradle_artifact_name(file_path: &str) -> Option<String> {
    use std::path::Path;
    let path = Path::new(file_path);
    path.parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(|s| s.to_string())
}

/// The dependencies a line of a `dependencies` block declares, each as
/// `<configuration>:<group>:<artifact>:<version>`. The coordinates are one
/// string, in either quote style, or a `group: 'g', name: 'a', version: 'v'`
/// map; both may be the argument of a parenthesised call (issue #183). A name
/// of a version catalog stands for one library or, if it is a bundle, for
/// several.
fn extract_gradle_dependencies(line: &str, around: &dyn Around) -> Vec<String> {
    let line = line.trim();

    let configs = [
        "implementation",
        "api",
        "compileOnly",
        "runtimeOnly",
        "testImplementation",
        "testCompileOnly",
        "testRuntimeOnly",
        "annotationProcessor",
        "kapt",
    ];

    for config in &configs {
        if let Some(rest) = line.strip_prefix(config) {
            let argument = rest.trim_start();
            let argument = argument.strip_prefix('(').unwrap_or(argument);
            let written = leading_string_literal(argument).or_else(|| map_coordinates(argument));
            // `apiVersion`: another name.
            let is_called = !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_');
            let libraries = match written {
                Some(library) => vec![library],
                None if is_called => around.libraries(leading_accessor(argument)),
                None => Vec::new(),
            };
            if !libraries.is_empty() {
                let of_config = |library| format!("{config}:{library}");
                return libraries.into_iter().map(of_config).collect();
            }
        }
    }
    Vec::new()
}

/// The path of names `text` starts with: `libs.nacos.client`.
fn leading_accessor(text: &str) -> &str {
    let text = text.trim_start();
    let end = text.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'));
    &text[..end.unwrap_or(text.len())]
}

/// `group: 'g', name: 'a', version: 'v'`, in any order → `g:a:v`, or `g:a`
/// without a version.
fn map_coordinates(argument: &str) -> Option<String> {
    let value = |key: &str| {
        argument.match_indices(key).find_map(|(at, _)| {
            let is_key = !argument[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_');
            let value = argument[at + key.len()..].trim_start().strip_prefix(':')?;
            leading_string_literal(value).filter(|_| is_key)
        })
    };
    let coordinates = format!("{}:{}", value("group")?, value("name")?);
    Some(match value("version") {
        Some(version) => format!("{coordinates}:{version}"),
        None => coordinates,
    })
}

/// `id 'java'`, `id "java"`, `id("java")`, `alias(libs.plugins.java)`.
fn try_extract_gradle_plugin(line: &str, around: &dyn Around) -> Option<String> {
    let line = line.trim();
    if let Some(accessor) = line.strip_prefix("alias(") {
        return around.plugin(leading_accessor(accessor));
    }
    let rest = line.strip_prefix("id")?;
    let rest = rest
        .strip_prefix('(')
        .or_else(|| rest.strip_prefix(char::is_whitespace))?;
    leading_string_literal(rest)
}

fn try_extract_gradle_task(line: &str) -> Option<String> {
    let name = line.trim().strip_prefix("task ")?;
    let task_name: String = name
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    if task_name.is_empty() {
        None
    } else {
        Some(task_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No file around the build file.
    struct Alone;

    impl Around for Alone {}

    /// The dependency a line declares.
    fn try_extract_gradle_dependency(line: &str) -> Option<String> {
        extract_gradle_dependencies(line, &Alone).pop()
    }

    #[test]
    fn test_extract_gradle_implementation_dependency() {
        let line = "implementation 'org.springframework.boot:spring-boot-starter-web:2.7.14'";
        let result = try_extract_gradle_dependency(line);
        assert!(result.is_some());
        assert_eq!(
            result.unwrap(),
            "implementation:org.springframework.boot:spring-boot-starter-web:2.7.14"
        );
    }

    #[test]
    fn test_extract_gradle_api_dependency() {
        let line = "api 'org.apache.commons:commons-lang3:3.13.0'";
        let result = try_extract_gradle_dependency(line);
        assert!(result.is_some());
        assert_eq!(
            result.unwrap(),
            "api:org.apache.commons:commons-lang3:3.13.0"
        );
    }

    #[test]
    fn test_extract_gradle_test_implementation() {
        let line = "testImplementation 'junit:junit:4.13.2'";
        let result = try_extract_gradle_dependency(line);
        assert!(result.is_some());
        assert_eq!(result.unwrap(), "testImplementation:junit:junit:4.13.2");
    }

    #[test]
    fn test_extract_gradle_compile_only() {
        let line = "compileOnly 'org.projectlombok:lombok:1.18.30'";
        let result = try_extract_gradle_dependency(line);
        assert!(result.is_some());
        assert_eq!(
            result.unwrap(),
            "compileOnly:org.projectlombok:lombok:1.18.30"
        );
    }

    #[test]
    fn test_extract_gradle_annotation_processor() {
        let line = "annotationProcessor 'org.projectlombok:lombok:1.18.30'";
        let result = try_extract_gradle_dependency(line);
        assert!(result.is_some());
        assert_eq!(
            result.unwrap(),
            "annotationProcessor:org.projectlombok:lombok:1.18.30"
        );
    }

    #[test]
    fn test_extract_gradle_runtime_only() {
        let line = "testRuntimeOnly 'org.junit.vintage:junit-vintage-engine:5.10.0'";
        let result = try_extract_gradle_dependency(line);
        assert!(result.is_some());
        assert_eq!(
            result.unwrap(),
            "testRuntimeOnly:org.junit.vintage:junit-vintage-engine:5.10.0"
        );
    }

    #[test]
    fn test_not_a_dependency_line() {
        assert!(try_extract_gradle_dependency("group = 'com.example'").is_none());
        assert!(try_extract_gradle_dependency("version = '1.0.0'").is_none());
        assert!(try_extract_gradle_dependency("repositories {").is_none());
        assert!(try_extract_gradle_dependency("mavenCentral()").is_none());
    }

    #[test]
    fn test_extract_gradle_plugin() {
        let result = try_extract_gradle_plugin("id 'java'", &Alone);
        assert_eq!(result, Some("java".to_string()));

        let result =
            try_extract_gradle_plugin("id 'org.springframework.boot' version '2.7.14'", &Alone);
        assert_eq!(result, Some("org.springframework.boot".to_string()));
    }

    #[test]
    fn test_extract_gradle_task() {
        let result = try_extract_gradle_task("task buildDocs(type: Copy) {");
        assert_eq!(result, Some("buildDocs".to_string()));

        let result = try_extract_gradle_task("task deployToServer {");
        assert_eq!(result, Some("deployToServer".to_string()));
    }

    /// Issue #183: every way the Groovy DSL writes a dependency.
    #[test]
    fn test_dependency_notations_are_alike() {
        for line in [
            "implementation 'org.x:lib:1.0'",
            "implementation \"org.x:lib:1.0\"",
            "implementation('org.x:lib:1.0')",
            "implementation(\"org.x:lib:1.0\") {",
            "implementation (\"org.x:lib:1.0\")",
            "implementation group: 'org.x', name: 'lib', version: '1.0'",
            "implementation(group: \"org.x\", name: \"lib\", version: \"1.0\")",
            "implementation name: 'lib', version: '1.0', group: 'org.x'",
        ] {
            assert_eq!(
                try_extract_gradle_dependency(line).as_deref(),
                Some("implementation:org.x:lib:1.0"),
                "{line}"
            );
        }
        assert_eq!(
            try_extract_gradle_dependency("api group: 'org.x', name: 'lib'").as_deref(),
            Some("api:org.x:lib")
        );
        for line in [
            "implementation project(':core')",
            "implementation(project(\":core\"))",
            "implementation files('libs/a.jar')",
            "implementationClass = \"com.x.Plugin\"",
            "implementation group: 'org.x'",
        ] {
            assert_eq!(try_extract_gradle_dependency(line), None, "{line}");
        }
    }

    #[test]
    fn test_leading_string_literal() {
        for (text, expected) in [
            ("'hello world' rest", Some("hello world")),
            (" \"hello\" rest", Some("hello")),
            ("\"it's\"", Some("it's")),
            (r"'it\'s'", Some("it's")),
            ("''", Some("")),
            ("\"\"\"many\"\"\"", Some("many")),
            ("'''", None),
            ("'open", None),
            ("no quotes", None),
            ("", None),
        ] {
            assert_eq!(leading_string_literal(text).as_deref(), expected, "{text}");
        }
    }

    #[test]
    fn test_full_gradle_extraction() {
        let source = r#"plugins {
    id 'java'
}
dependencies {
    implementation 'org.springframework.boot:spring-boot-starter-web:2.7.14'
    testImplementation 'junit:junit:4.13.2'
}
task myTask {
    println 'hello'
}"#;
        let entities = extract_entities_gradle(source, "build.gradle", "test-repo", &Alone);

        assert_eq!(entities.len(), 5);

        // Project identity
        let proj_id = entities
            .iter()
            .find(|e| e.kind == EntityKind::ProjectIdentity);
        assert!(proj_id.is_some());

        // Plugin
        let plugin = entities.iter().find(|e| e.kind == EntityKind::BuildPlugin);
        assert!(plugin.is_some());
        assert_eq!(plugin.unwrap().name, "java");

        // Dependencies
        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 2);

        // Task
        let task = entities.iter().find(|e| e.kind == EntityKind::BuildTask);
        assert!(task.is_some());
        assert_eq!(task.unwrap().name, "myTask");

        // Repo name preserved
        assert!(entities.iter().all(|e| e.repo_name == "test-repo"));
    }

    #[test]
    fn test_gradle_project_identity_extraction() {
        let source = r#"group = 'com.example'
version = '1.0.0'
plugins {
    id 'java'
}
dependencies {
    implementation 'org.springframework.boot:spring-boot-starter-web:2.7.14'
}"#;
        let entities =
            extract_entities_gradle(source, "/tmp/my-app/build.gradle", "test-repo", &Alone);

        let proj_ids: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ProjectIdentity)
            .collect();
        assert_eq!(proj_ids.len(), 1);
        assert_eq!(proj_ids[0].name, "com.example:my-app");
        assert_eq!(proj_ids[0].fqn, "gradle:com.example:my-app");
        assert!(
            proj_ids[0]
                .signature
                .as_ref()
                .unwrap()
                .contains("build_system: gradle")
        );
        assert!(
            proj_ids[0]
                .signature
                .as_ref()
                .unwrap()
                .contains("version: 1.0.0")
        );
    }

    #[test]
    fn test_gradle_project_identity_group_with_equals() {
        let source = r#"group='com.acme'
version='2.5.0'
dependencies {
    implementation 'com.example:dep:1.0'
}"#;
        let entities =
            extract_entities_gradle(source, "/tmp/acme-lib/build.gradle", "test-repo", &Alone);

        let proj_ids: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ProjectIdentity)
            .collect();
        assert_eq!(proj_ids.len(), 1);
        assert_eq!(proj_ids[0].name, "com.acme:acme-lib");
        assert_eq!(proj_ids[0].fqn, "gradle:com.acme:acme-lib");
    }

    /// Issue #184: a build file at the repository root has no parent
    /// directory in its path; double quotes read as single ones (#183).
    #[test]
    fn test_gradle_root_project_identity() {
        let source = "group = \"org.qagrid\"\nversion = \"2.3.0\"\n";
        struct AtRoot(Option<&'static str>);
        impl Around for AtRoot {
            fn root_project(&self) -> Option<String> {
                self.0.map(str::to_string)
            }
        }
        let identity = |file: &str, root| {
            let entities = extract_entities_gradle(source, file, "test-repo", &AtRoot(root));
            entities[0].fqn.clone()
        };
        assert_eq!(
            identity("build.gradle", Some("gridcore")),
            "gradle:org.qagrid:gridcore"
        );
        assert_eq!(identity("build.gradle", None), "gradle:org.qagrid:unknown");
        assert_eq!(
            identity("core/build.gradle", Some("gridcore")),
            "gradle:org.qagrid:core"
        );
        for (settings, expected) in [
            ("include 'a'\nrootProject.name = 'grid'\n", Some("grid")),
            ("rootProject.name=\"grid\"", Some("grid")),
            ("rootProject.name = \"${prefix}-grid\"", None),
            ("include 'a'", None),
            (
                "/*\nrootProject.name = 'old'\n*/\nrootProject.name = 'grid'",
                Some("grid"),
            ),
        ] {
            assert_eq!(root_project_name(settings).as_deref(), expected);
        }
    }

    #[test]
    fn test_groovy_comments_are_skipped() {
        let source = r#"// This is a comment
dependencies {
    // implementation 'commented:out:1.0.0'
    implementation 'org.example:real-dep:1.0.0'
}
/*
 * Block comment
 * implementation 'org.example:ignored:2.0.0'
 */"#;
        let entities = extract_entities_gradle(source, "build.gradle", "test-repo", &Alone);

        // Only the real dependency should be extracted (not commented ones)
        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].name, "implementation:org.example:real-dep:1.0.0");
    }

    /// Issue #263: a comment ends where it is closed, whatever its lines
    /// start with, and a string holds none.
    #[test]
    fn what_a_comment_holds_declares_nothing() {
        let source = r#"/*
group = 'org.old'
version = '0.1'
*/
group = 'org.qa'
plugins {
    /*
    id 'old-plugin'
    */ id 'java' // id 'none'
}
sourceSets { main { java { exclude '**/*.java' } } }
dependencies {
    /*
    implementation 'org.qa:dead:1.0'
    */
    /* pinned */ implementation 'org.qa:one:1.0'
    api 'org.qa:two:2.0' /* implementation 'org.qa:dead:2.0' */
    /** api 'org.qa:dead:3.0' */
    runtimeOnly 'org.qa:three:3.0' // used by "it's"
}
/*
task oldTask {
}
*/
task newTask {
}
"#;
        let entities = extract_entities_gradle(source, "app/build.gradle", "test-repo", &Alone);
        let found: Vec<(&str, usize)> = entities
            .iter()
            .map(|e| (e.name.as_str(), e.start_line))
            .collect();
        assert_eq!(
            found,
            [
                ("org.qa:app", 1),
                ("java", 9),
                ("implementation:org.qa:one:1.0", 16),
                ("api:org.qa:two:2.0", 17),
                ("runtimeOnly:org.qa:three:3.0", 19),
                ("newTask", 25),
            ]
        );
        assert_eq!(
            entities[0].signature.as_deref(),
            Some("version: unknown, build_system: gradle")
        );
        // The line is kept as its file has it.
        assert_eq!(
            entities[4].docstring.as_deref(),
            Some("runtimeOnly 'org.qa:three:3.0' // used by \"it's\"")
        );
    }

    /// Issue #273: a block sets the `group` and the `version` of what it
    /// configures, unless that is the project.
    #[test]
    fn a_project_has_the_group_no_other_block_sets() {
        const OWN: &str = "\ngroup = 'org.qa'\nversion = '1.0'\n";
        for block in [
            "task manual {\n    group = 'docs'\n    version = '9'\n}",
            "task manual { group = 'docs'; version = '9' }",
            "tasks.register('manual') {\n    group = 'docs'\n    version = '9'\n}",
            "tasks.register(\n    'manual',\n    Copy\n) {\n    group 'docs'\n    version '9'\n}",
            "tasks.withType(Jar) {\n    if (it) {\n        group = 'docs'\n        version = '9'\n    }\n}",
            "publishing {\n    publications {\n        maven(Publication) {\n            version = '9'\n        }\n    }\n}",
            "plugins {\n    id 'org.x' \\\n    version '9'\n}",
            "configure(project(':docs')) {\n    group = 'docs'\n    version = '9'\n}",
            "subprojects {\n    group = 'docs'\n    version = '9'\n}",
            "def shown = {\n    group = 'docs'\n    version = '9'\n}",
            "def text = '''\ngroup = 'docs'\nversion = '9'\n'''",
            "copy(\n    group: 'docs',\n    version: '9'\n)",
            "println \"}\"\ntask manual {\n    println '}'\n    group = 'docs'\n    version = '9'\n}",
        ] {
            for source in [format!("{block}{OWN}"), format!("{OWN}{block}")] {
                assert_eq!(coordinates(&source), ["org.qa", "1.0"], "{source}");
            }
        }
        // What only a block of another thing sets is not told of the project.
        let source = "task manual {\n    group = 'docs'\n    version = '9'\n}";
        assert_eq!(coordinates(source), ["unknown", "unknown"]);
    }

    /// Issue #273: these blocks are of the project too, that of its
    /// subprojects when nothing else tells.
    #[test]
    fn some_blocks_are_of_the_project() {
        const OWN: &str = "    group = 'org.qa'\n    version = '1.0'\n";
        for source in [
            format!("allprojects {{\n{OWN}}}"),
            format!("allprojects {{ project ->\n{OWN}}}"),
            format!("configure(allprojects) {{ project ->\n{OWN}}}"),
            format!("allprojects {{\n    tasks.withType(Test) {{ group = 'docs' }}\n{OWN}}}"),
            "allprojects { group = 'org.qa'; version = '1.0' }".to_string(),
            format!("if (release) {{\n{OWN}}} else {{\n    version = '1.0-SNAPSHOT'\n}}"),
            format!("if (!release) {{\n    group = other\n}} else {{\n{OWN}}}"),
            format!("if (release)\n{{\n{OWN}}}"),
            format!("try {{\n{OWN}}} catch (ignored) {{\n    version = 'none'\n}}"),
            format!("subprojects {{\n{OWN}}}"),
            format!("configure(subprojects) {{\n{OWN}}}"),
            "group='org.qa'\nversion \"1.0\"".to_string(),
            "group 'org.qa'; version '1.0'".to_string(),
            "group = \"\"\"org.qa\"\"\"\nversion = '1.0' // '2.0'".to_string(),
        ] {
            assert_eq!(coordinates(&source), ["org.qa", "1.0"], "{source}");
        }
    }

    /// Issue #296: what a build file gives its subprojects is in a block of
    /// theirs, wherever that one is.
    #[test]
    fn a_build_file_gives_its_subprojects_a_group() {
        for (source, expected) in [
            ("group = 'org.qa'", None),
            ("allprojects { group = 'org.qa' }", Some("org.qa")),
            (
                "group = 'org.root'\nsubprojects {\n    group 'org.qa'\n}",
                Some("org.qa"),
            ),
            (
                "configure(subprojects) { project ->\n    group = \"org.qa\"\n}",
                Some("org.qa"),
            ),
            (
                "subprojects { project -> group = 'org.qa' }",
                Some("org.qa"),
            ),
            (
                "allprojects { group = 'org.all' }\nsubprojects { group = 'org.qa' }",
                Some("org.qa"),
            ),
            (
                "allprojects {\n    if (release) {\n        group = 'org.qa'\n    }\n}",
                Some("org.qa"),
            ),
            (
                "if (release) {\n    allprojects { group = 'org.qa' }\n    group = 'org.root'\n}",
                Some("org.qa"),
            ),
            (
                "subprojects {\n    tasks.withType(Jar) { group = 'build' }\n}\ngroup = 'org.root'",
                None,
            ),
            ("configure(project(':docs')) { group = 'org.docs' }", None),
            ("allprojects { group = rootGroup }", None),
        ] {
            assert_eq!(
                set_for_subprojects(source, "group").as_deref(),
                expected,
                "{source}"
            );
        }
    }

    /// The group and the version of the project of `source`.
    fn coordinates(source: &str) -> [String; 2] {
        let entities = extract_entities_gradle(source, "app/build.gradle", "test-repo", &Alone);
        let group = entities[0].name.strip_suffix(":app").unwrap();
        let signature = entities[0].signature.as_deref().unwrap();
        let version = signature
            .strip_prefix("version: ")
            .and_then(|rest| rest.strip_suffix(", build_system: gradle"));
        [group.to_string(), version.unwrap().to_string()]
    }
}
