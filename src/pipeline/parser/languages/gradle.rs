pub(crate) mod catalog;

use std::ops::Range;
use std::path::Path;

use super::groovy::{Code, Language, without_comments};
use crate::models::{EntityKind, ParsedEntity};
use crate::pipeline::parser::utils::leading_string_literal;

/// What the files around a build file tell of its project, and of the names it
/// takes from them.
pub(crate) trait Around {
    /// Whether the file is the build file of a project, not another script of
    /// the build: it has the identity of the project then.
    fn is_build_file(&self) -> bool {
        true
    }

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

/// The configurations whose dependencies are read.
const CONFIGURATIONS: [&str; 9] = [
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

/// The functions given a dependency to tell what is taken of it.
const VARIANTS: [&str; 3] = ["platform", "enforcedPlatform", "testFixtures"];

/// The group of the libraries and of the plugins that `kotlin("…")` names.
const KOTLIN: &str = "org.jetbrains.kotlin";

/// How many characters of its line an entity keeps: one line may declare
/// thousands of them.
const MAX_WRITTEN_CHARS: usize = 500;

/// How many tokens of a statement may come before its `val`: annotations and
/// modifiers.
const MAX_BEFORE_VAL: usize = 64;

/// The entities of a Gradle build file, or of another script of a build. Its
/// project is named after the file's directory or, at the repository root, as
/// the files `around` it tell. The group and the version are those it sets,
/// else those the build files above give it, else those of
/// `gradle.properties`. What a comment holds declares nothing, whether it spans
/// several lines or not (issue #263). One in Kotlin says what one in Groovy
/// does (issue #309).
pub(crate) fn extract_entities_gradle(
    source: &str,
    file_path: &str,
    repo_name: &str,
    around: &dyn Around,
) -> Vec<ParsedEntity> {
    let path = Path::new(file_path);
    let file = BuildFile {
        code: Code::of_file(source, Language::of(path)),
        around,
    };
    let entity = |name: &str, kind, fqn: &str, signature, docstring, line| {
        ParsedEntity::new(
            name, kind, fqn, signature, docstring, "gradle", file_path, line, line, None, repo_name,
        )
    };
    let mut entities = Vec::new();
    if around.is_build_file() {
        let set = |key| file.set_for_project(key).unwrap_or("unknown".to_string());
        let (group_id, version) = (set("group"), set("version"));
        let directory = path.parent().and_then(Path::file_name);
        let artifact_id = directory
            .and_then(|name| Some(name.to_str()?.to_string()))
            .or_else(|| around.root_project())
            .unwrap_or("unknown".to_string());
        let name = format!("{group_id}:{artifact_id}");
        entities.push(entity(
            &name,
            EntityKind::ProjectIdentity,
            &format!("gradle:{name}"),
            Some(format!("version: {version}, build_system: gradle")),
            Some(format!("Gradle project identity: {name}")),
            1,
        ));
    }

    let lines: Vec<&str> = source.lines().map(str::trim).collect();
    entities.extend(file.declared().into_iter().map(|(line, kind, name)| {
        let written = lines.get(line - 1);
        let written = written.map(|line| line.chars().take(MAX_WRITTEN_CHARS).collect());
        entity(&name, kind, &name, None, written, line)
    }));
    entities
}

struct BuildFile<'s, 'a> {
    code: Code<'s>,
    around: &'a dyn Around,
}

/// What a token of a build file is in: the file, or a pair of brackets.
struct Level<'s> {
    /// The index of the bracket that ends it.
    end: usize,
    /// The name of the innermost block, this one included.
    block: Option<&'s str>,
    /// Whether it holds statements, not arguments.
    is_block: bool,
    /// The first token of the statement being read.
    statement: usize,
}

impl BuildFile<'_, '_> {
    /// The `key`, `group` or `version`, of the project: what the file sets,
    /// what the files around give it, or else what it sets for its subprojects.
    /// A block may set one of its own, as that of a task does, wherever it is
    /// in the file (issue #273).
    fn set_for_project(&self, key: &str) -> Option<String> {
        self.code
            .string_set(key, None, is_of_project)
            .or_else(|| self.around.set_above(key))
            .or_else(|| self.around.property(key))
            .or_else(|| self.code.string_set(key, None, is_of_projects))
    }

    /// The dependencies, the plugins and the tasks the file declares, each on
    /// the line its statement starts on.
    fn declared(&self) -> Vec<(usize, EntityKind, String)> {
        let mut declared = Vec::new();
        let mut levels = vec![Level {
            end: usize::MAX,
            block: None,
            is_block: true,
            statement: 0,
        }];
        for (index, token) in self.code.tokens.iter().enumerate() {
            while levels.pop_if(|level| level.end <= index).is_some() {}
            let Some(level) = levels.last_mut() else {
                break;
            };
            let mut found = Vec::new();
            if level.is_block && self.code.starts_statement(index) {
                level.statement = index;
                let dependencies = self.dependencies(index).into_iter();
                found.extend(dependencies.map(|name| (EntityKind::BuildDependency, name)));
                let plugin = self.plugin(index, level.block);
                found.extend(plugin.map(|name| (EntityKind::BuildPlugin, name)));
            }
            let task = self.task(index, level);
            found.extend(task.map(|name| (EntityKind::BuildTask, name)));
            let line = self.code.tokens[level.statement].line;
            declared.extend(found.into_iter().map(|(kind, name)| (line, kind, name)));

            if token.is_opening() {
                let is_block = token.is("{");
                let level = Level {
                    end: self.code.closing(index),
                    block: if is_block {
                        self.code.block_name(index)
                    } else {
                        level.block
                    },
                    is_block,
                    statement: level.statement,
                };
                levels.push(level);
            }
        }
        declared
    }

    /// The dependencies the statement starting at `first` declares, each as
    /// `<configuration>:<group>:<artifact>:<version>`: `implementation(…)`,
    /// `"implementation"(…)`, `add("implementation", …)`.
    fn dependencies(&self, first: usize) -> Vec<String> {
        let mut arguments = self.arguments(first + 1);
        let configuration = match self.code.word(first) {
            Some("add") if !arguments.is_empty() => self.string(arguments.remove(0).start),
            Some(name) => Some(name.to_string()),
            None => self.string(first),
        };
        let is_read = |name: &String| CONFIGURATIONS.contains(&name.as_str());
        let Some(configuration) = configuration.filter(is_read) else {
            return Vec::new();
        };
        self.libraries(arguments)
            .into_iter()
            .map(|library| format!("{configuration}:{library}"))
            .collect()
    }

    /// The libraries a configuration is given as its `arguments`, each as
    /// `<group>:<artifact>[:<version>]`. A name of a version catalog stands for
    /// one or, if it is a bundle, for several.
    fn libraries(&self, arguments: Vec<Range<usize>>) -> Vec<String> {
        let mut libraries = Vec::new();
        let mut pending = vec![arguments];
        while let Some(arguments) = pending.pop() {
            if let Some(library) = self.coordinates(&arguments) {
                libraries.push(library);
                continue;
            }
            for argument in arguments {
                let first = argument.start;
                if let Some(library) = self.string(first) {
                    libraries.push(library);
                    continue;
                }
                let (mut names, next) = self.path(first);
                let called = self.code.is(next, "(").then(|| names.pop()).flatten();
                match called {
                    Some("kotlin") => libraries.extend(self.kotlin_library(next)),
                    Some(name) if VARIANTS.contains(&name) => {
                        pending.push(self.code.parts(next));
                    }
                    // `[group: 'org.x', name: 'lib']`
                    None if self.code.is(first, "[") => pending.push(self.code.parts(first)),
                    None | Some("get") if !names.is_empty() => {
                        libraries.extend(self.around.libraries(&accessor(&names)));
                    }
                    _ => {}
                }
            }
        }
        libraries
    }

    /// `group: 'g', name: 'a', version: 'v'`, in any order, and `"g", "a", "v"`
    /// → `g:a:v`, or `g:a` without a version.
    fn coordinates(&self, arguments: &[Range<usize>]) -> Option<String> {
        let part = |place, name| {
            let part = self.argument(arguments, place, name);
            // Each of `'g:a:v', 'g:b:v'` is one whole.
            part.filter(|part| !part.contains(':'))
        };
        let coordinates = format!("{}:{}", part(0, "group")?, part(1, "name")?);
        Some(match part(2, "version") {
            Some(version) => format!("{coordinates}:{version}"),
            None => coordinates,
        })
    }

    /// `kotlin("stdlib", "2.0")`, its arguments being at `open`.
    fn kotlin_library(&self, open: usize) -> Option<String> {
        let arguments = self.code.parts(open);
        let module = self.argument(&arguments, 0, "module")?;
        let library = format!("{KOTLIN}:kotlin-{module}");
        Some(match self.argument(&arguments, 1, "version") {
            Some(version) => format!("{library}:{version}"),
            None => library,
        })
    }

    /// The plugin that the statement starting at `first`, in the block called
    /// `block`, applies.
    fn plugin(&self, first: usize, block: Option<&str>) -> Option<String> {
        let (names, next) = self.path(first);
        if names == ["apply"] {
            let plugin = self.named(&self.arguments(next), "plugin")?;
            return self.string(plugin);
        }
        if block != Some("plugins") || names.is_empty() {
            return None;
        }
        let argument = || Some(self.arguments(next).first()?.start);
        match names[..] {
            ["id"] => self.string(argument()?),
            ["kotlin"] => Some(format!("{KOTLIN}.{}", self.string(argument()?)?)),
            ["alias"] => self.around.plugin(&accessor(&self.path(argument()?).0)),
            ["val"] => None,
            // `java`, `java-library` between backticks.
            _ => {
                let is_alone = self.end_of_statement(first) == next
                    || matches!(self.code.word_beside(next), Some("version" | "apply"));
                is_alone.then(|| names.join("."))
            }
        }
    }

    /// The task that the word at `index`, in a statement of `level`, registers.
    fn task(&self, index: usize, level: &Level<'_>) -> Option<String> {
        let word = self.code.word(index)?;
        let is_member = self.code.before(index).is_some_and(|dot| dot.is("."));
        // `tasks.register("docs")`, `tasks { register("docs") }`
        let called_on = match is_member {
            true => index.checked_sub(2).and_then(|at| self.code.word(at)),
            false => level.block,
        };
        let is_of_tasks = called_on == Some("tasks");
        match word {
            "register" | "create" if is_of_tasks => self.task_name(index + 1),
            // `val docs by tasks.registering(Copy::class)`
            "registering" | "creating" if is_of_tasks => {
                let mut statement = (level.statement..index).take(MAX_BEFORE_VAL);
                let val = statement.find(|&at| self.code.word(at) == Some("val"))?;
                self.code.word(val + 1).map(str::to_string)
            }
            "task" if !is_member => match self.code.word_beside(index + 1) {
                // `task docs(type: Copy)`, not `task instanceof Copy`.
                Some(name) if index == level.statement => {
                    let is_name = self.code.word_beside(index + 2).is_none();
                    is_name.then(|| name.to_string())
                }
                _ => self.task_name(index + 1),
            },
            _ => None,
        }
    }

    /// The name of the task that a call registers, its arguments being at
    /// `next`. Without parentheses, it is the first of them.
    fn task_name(&self, next: usize) -> Option<String> {
        let next = self.after_types(next);
        let arguments = if self.code.is(next, "(") {
            self.code.parts(next)
        } else {
            let first = self.code.get(next).filter(|token| !token.starts_line);
            Vec::from_iter(first.map(|_| next..next + 1))
        };
        self.argument(&arguments, 0, "name")
    }

    /// The index after the type arguments that a call may have at `next`.
    fn after_types(&self, next: usize) -> usize {
        let types = self.code.is(next, "<");
        let after = types.then(|| self.code.after_type_arguments(next));
        after.flatten().unwrap_or(next)
    }

    /// The arguments that a call has at `next`: those between parentheses, or in
    /// Groovy up to the end of the statement.
    fn arguments(&self, next: usize) -> Vec<Range<usize>> {
        let code = &self.code;
        let next = self.after_types(next);
        if code.is(next, "(") {
            return code.parts(next);
        }
        let is_value =
            code.word(next).is_some() || self.string(next).is_some() || code.is(next, "[");
        if is_value && !code.tokens[next].starts_line {
            code.separated(next..self.end_of_statement(next))
        } else {
            Vec::new()
        }
    }

    /// The index after the statement that the token at `index` is one of.
    fn end_of_statement(&self, index: usize) -> usize {
        let code = &self.code;
        let mut next = code.after(index);
        let is_end = |next| [";", "}", ")", "]"].iter().any(|end| code.is(next, end));
        while next < code.tokens.len() && !is_end(next) && !code.starts_statement(next) {
            next = code.after(next);
        }
        next
    }

    /// The string given to the parameter `name`, by its name or in its `place`.
    fn argument(&self, arguments: &[Range<usize>], place: usize, name: &str) -> Option<String> {
        let in_place = || Some(arguments.get(place)?.start);
        self.string(self.named(arguments, name).or_else(in_place)?)
    }

    /// Where the value is that `arguments` give to `name`: `name: 'lib'`,
    /// `name = "lib"`.
    fn named(&self, arguments: &[Range<usize>], name: &str) -> Option<usize> {
        let is_given = |at| self.code.is(at, ":") || self.code.is(at, "=");
        let mut names = arguments.iter().map(|argument| argument.start);
        let at = names.find(|&at| self.code.word(at) == Some(name) && is_given(at + 1))?;
        Some(at + 2)
    }

    fn string(&self, index: usize) -> Option<String> {
        self.code.get(index)?.literal()
    }

    /// The names that dots separate from `index` on, and the index after them.
    fn path(&self, index: usize) -> (Vec<&str>, usize) {
        let mut names = Vec::new();
        let mut next = index;
        while let Some(name) = self.code.word(next) {
            names.push(name);
            next += 1;
            if !(self.code.is(next, ".") && self.code.word(next + 1).is_some()) {
                break;
            }
            next += 1;
        }
        (names, next)
    }
}

/// What a version catalog knows `names` as: those of the root project are the
/// same (`rootProject.libs.junit`).
fn accessor(names: &[&str]) -> String {
    let of_project = |name: &&&str| matches!(**name, "project" | "rootProject");
    let names: Vec<&str> = names.iter().skip_while(of_project).copied().collect();
    names.join(".")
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
pub(crate) fn set_for_subprojects(source: &str, language: Language, key: &str) -> Option<String> {
    let code = Code::of_file(source, language);
    ["subprojects", "allprojects"]
        .into_iter()
        .find_map(|block| code.string_set(key, Some(block), is_of_projects))
}

/// The settings files that may name the root project of the build, relative
/// to its directory.
pub(crate) const SETTINGS_FILES: &[&str] = &["settings.gradle", "settings.gradle.kts"];

/// The `rootProject.name` a settings file sets, unless it is computed.
pub(crate) fn root_project_name(settings: &str, language: Language) -> Option<String> {
    without_comments(settings, language)
        .lines()
        .filter_map(|line| line.trim().strip_prefix("rootProject.name"))
        .find_map(|rest| leading_string_literal(rest.trim_start_matches([' ', '='])))
        .filter(|name| !name.is_empty() && !name.contains('$'))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No file around the build file.
    struct Alone;

    impl Around for Alone {}

    /// The dependency a line declares.
    fn try_extract_gradle_dependency(line: &str) -> Option<String> {
        declared("build.gradle", line, false).pop()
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
        let source =
            "plugins {\n    id 'java'\n    id 'org.springframework.boot' version '2.7.14'\n}";
        assert_eq!(
            declared("build.gradle", source, false),
            ["java", "org.springframework.boot"]
        );
    }

    #[test]
    fn test_extract_gradle_task() {
        let source = "task buildDocs(type: Copy) {\n}\ntask deployToServer {\n}";
        assert_eq!(
            declared("build.gradle", source, false),
            ["buildDocs", "deployToServer"]
        );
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
            let name = root_project_name(settings, Language::Groovy);
            assert_eq!(name.as_deref(), expected);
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
            let group = set_for_subprojects(source, Language::Groovy, "group");
            assert_eq!(group.as_deref(), expected, "{source}");
        }
    }

    /// The files around a build file, with a version catalog.
    struct Catalog;

    impl Around for Catalog {
        fn libraries(&self, accessor: &str) -> Vec<String> {
            let libraries: &[&str] = match accessor {
                "libs.nacos.client" => &["com.nacos:nacos-client:2.0"],
                "libs.bundles.web" => &["org.x:http:1.0", "org.x:json:1.0"],
                _ => &[],
            };
            libraries.iter().map(ToString::to_string).collect()
        }

        fn plugin(&self, accessor: &str) -> Option<String> {
            (accessor == "libs.plugins.kotlin.jvm").then(|| "org.jetbrains.kotlin.jvm".to_string())
        }
    }

    /// What `source`, the build file `file`, declares besides its project: the
    /// names, each after the line and the kind when they are `placed`.
    fn declared(file: &str, source: &str, placed: bool) -> Vec<String> {
        extract_entities_gradle(source, file, "test-repo", &Catalog)
            .into_iter()
            .filter(|entity| entity.kind != EntityKind::ProjectIdentity)
            .map(|entity| match placed {
                true => format!("{} {} {}", entity.start_line, entity.kind, entity.name),
                false => entity.name,
            })
            .collect()
    }

    /// Asserts that the two forms of each case, the first in Groovy and the
    /// second in Kotlin, declare the same in a block called `block`.
    fn assert_alike(block: &str, cases: &[(&str, &str, &[&str])]) {
        for (groovy, kotlin, expected) in cases {
            for (file, written) in [("build.gradle", groovy), ("build.gradle.kts", kotlin)] {
                let source = format!("{block} {{\n{written}\n}}\n");
                assert_eq!(declared(file, &source, false), *expected, "{source}");
            }
        }
    }

    /// Issue #309: a dependency is the same in both languages.
    #[test]
    fn a_dependency_is_alike_in_both_languages() {
        assert_alike(
            "dependencies",
            &[
                (
                    "implementation 'org.x:lib:1.0'",
                    r#"implementation("org.x:lib:1.0")"#,
                    &["implementation:org.x:lib:1.0"],
                ),
                (
                    "api('org.x:lib:1.0') { transitive = false }",
                    r#"api("org.x:lib:1.0") { isTransitive = false }"#,
                    &["api:org.x:lib:1.0"],
                ),
                (
                    "testImplementation(\n    'org.x:lib:1.0'\n)",
                    "testImplementation(\n    \"org.x:lib:1.0\",\n)",
                    &["testImplementation:org.x:lib:1.0"],
                ),
                (
                    "implementation group: 'org.x', name: 'lib', version: '1.0'",
                    r#"implementation(group = "org.x", name = "lib", version = "1.0")"#,
                    &["implementation:org.x:lib:1.0"],
                ),
                (
                    "implementation name: 'lib',\n    group: 'org.x'",
                    "implementation(\n    name = \"lib\",\n    group = \"org.x\",\n)",
                    &["implementation:org.x:lib"],
                ),
                (
                    "implementation \"org.x:lib:$libVersion\"",
                    r#"implementation("org.x:lib:$libVersion")"#,
                    &["implementation:org.x:lib:$libVersion"],
                ),
                (
                    r#"implementation "org.x:lib:${versions["lib"]}""#,
                    r#"implementation("org.x:lib:${versions["lib"]}")"#,
                    &[r#"implementation:org.x:lib:${versions["lib"]}"#],
                ),
                (
                    "implementation platform('org.x:bom:1.0')",
                    r#"implementation(platform("org.x:bom:1.0"))"#,
                    &["implementation:org.x:bom:1.0"],
                ),
                (
                    "api(enforcedPlatform(group: 'org.x', name: 'bom', version: '1.0')) { transitive = false }",
                    r#"api(enforcedPlatform("org.x:bom:1.0")) { isTransitive = false }"#,
                    &["api:org.x:bom:1.0"],
                ),
                (
                    "testImplementation testFixtures('org.x:lib:1.0')",
                    r#"testImplementation(testFixtures("org.x:lib:1.0"))"#,
                    &["testImplementation:org.x:lib:1.0"],
                ),
                (
                    "implementation libs.nacos.client",
                    "implementation(libs.nacos.client) { isTransitive = false }",
                    &["implementation:com.nacos:nacos-client:2.0"],
                ),
                (
                    "implementation platform(libs.nacos.client.get())",
                    "implementation(project.dependencies.platform(rootProject.libs.nacos.client.get()))",
                    &["implementation:com.nacos:nacos-client:2.0"],
                ),
                (
                    "api libs.bundles.web",
                    "api(libs.bundles.web)",
                    &["api:org.x:http:1.0", "api:org.x:json:1.0"],
                ),
                (
                    "\"implementation\"('org.x:lib:1.0')",
                    r#""implementation"("org.x:lib:1.0")"#,
                    &["implementation:org.x:lib:1.0"],
                ),
                (
                    "add('implementation', 'org.x:lib:1.0')",
                    r#"add("implementation", platform("org.x:lib:1.0"))"#,
                    &["implementation:org.x:lib:1.0"],
                ),
                (
                    "implementation project(':core')\nimplementation files('libs/a.jar')\napi gradleApi()\napi projects.core",
                    "implementation(project(\":core\"))\nimplementation(files(\"libs/a.jar\"))\napi(gradleApi())\napi(projects.core)",
                    &[],
                ),
            ],
        );
    }

    /// Issue #309: so are a plugin and a task.
    #[test]
    fn plugins_and_tasks_are_alike_in_both_languages() {
        assert_alike(
            "plugins",
            &[
                (
                    "id 'org.x.lib' version '1.0' apply false\nid('java')",
                    "id(\"org.x.lib\") version \"1.0\" apply false\nid(\"java\")",
                    &["org.x.lib", "java"],
                ),
                (
                    "alias(libs.plugins.kotlin.jvm) apply false\nalias(libs.plugins.unknown)",
                    "alias(libs.plugins.kotlin.jvm) apply false\nalias(libs.plugins.unknown)",
                    &["org.jetbrains.kotlin.jvm"],
                ),
            ],
        );
        assert_alike(
            "subprojects",
            &[
                (
                    "apply plugin: 'org.x.lib'\napply from: 'other.gradle'",
                    "apply(plugin = \"org.x.lib\")\napply(from = \"other.gradle.kts\")",
                    &["org.x.lib"],
                ),
                (
                    "task docs(type: Copy) { }\ntask('site') { }",
                    "task<Copy>(\"docs\") { }\ntask(\"site\") { }",
                    &["docs", "site"],
                ),
                (
                    "tasks.register('docs')\ntasks.register('site', Copy) { }",
                    "tasks.register(\"docs\")\ntasks.register<Copy>(\"site\") { }",
                    &["docs", "site"],
                ),
                (
                    "tasks.create name: 'docs', type: Copy\ndef site = project.tasks.create(type: Copy, name: 'site')",
                    "tasks.create(\"docs\")\nval site = project.tasks.create(\"site\", Copy::class)",
                    &["docs", "site"],
                ),
            ],
        );
        assert_alike(
            "tasks",
            &[(
                "register('docs') { }\ncreate('site', Copy)",
                "register(\"docs\") { }\nval site = create<Copy>(\"site\")",
                &["docs", "site"],
            )],
        );
    }

    /// Issue #309: what the Kotlin DSL alone has.
    #[test]
    fn kotlin_has_forms_of_its_own() {
        for (source, expected) in [
            (
                r#"dependencies { implementation("org.x", "lib", "1.0"); api("org.x", "lib") }"#,
                &["implementation:org.x:lib:1.0", "api:org.x:lib"][..],
            ),
            (
                r#"dependencies { implementation("org.x", "lib", version = "1.0") }"#,
                &["implementation:org.x:lib:1.0"],
            ),
            (
                "dependencies {\n    implementation(kotlin(\"stdlib\"))\n    testImplementation(kotlin(\"test\", \"2.0\"))\n    api(platform(kotlin(\"bom\", version = \"2.0\")))\n}",
                &[
                    "implementation:org.jetbrains.kotlin:kotlin-stdlib",
                    "testImplementation:org.jetbrains.kotlin:kotlin-test:2.0",
                    "api:org.jetbrains.kotlin:kotlin-bom:2.0",
                ],
            ),
            (
                "plugins {\n    java\n    `java-library`; application\n    `kotlin-dsl` apply false\n    kotlin(\"jvm\") version \"2.0\"\n    kotlin(\"plugin.spring\")\n}",
                &[
                    "java",
                    "java-library",
                    "application",
                    "kotlin-dsl",
                    "org.jetbrains.kotlin.jvm",
                    "org.jetbrains.kotlin.plugin.spring",
                ],
            ),
            ("plugins { java }", &["java"]),
            (
                "val docs by tasks.registering(Copy::class) { }\nprivate val site: Task by project.tasks.creating",
                &["docs", "site"],
            ),
            (
                "tasks {\n    val docs by registering(Copy::class) { }\n    val `my-site` by creating\n}",
                &["docs", "my-site"],
            ),
        ] {
            assert_eq!(
                declared("build.gradle.kts", source, false),
                expected,
                "{source}"
            );
        }
    }

    /// Issue #309: neither comments nor strings declare anything, nor do other
    /// functions with the names of those that do.
    #[test]
    fn what_only_looks_like_a_declaration_is_none() {
        for (file, source) in [
            (
                "build.gradle.kts",
                "/* implementation(\"org.x:a:1.0\") /* nested */\nimplementation(\"org.x:b:1.0\") */",
            ),
            (
                "build.gradle.kts",
                "val text = \"\"\"\nimplementation(\"org.x:lib:1.0\")\nC:\\\"\"\"\nval ratio = a / b // implementation(\"org.x:lib:1.0\")",
            ),
            (
                "build.gradle.kts",
                "fun implementation(notation: String) = notation\nval api = helper.api(\"org.x:lib:1.0\")\nhelper.implementation(\"org.x:lib:1.0\")",
            ),
            (
                "build.gradle.kts",
                "java { toolchain { } }\nkotlin(\"jvm\")\nid(\"org.x.lib\")\nplugins { println(\"java\"); val version = 1 }",
            ),
            (
                "build.gradle.kts",
                "gradlePlugin { plugins { create(\"site\") { id = \"org.x.site\" }; register(\"docs\") { id = \"org.x.docs\" } } }",
            ),
            (
                "build.gradle.kts",
                "tasks.named(\"test\") { }\ntasks.test { }\ntasks.withType<Test> { register(\"x\") }\nconfigurations.create(\"extra\")\nval main by sourceSets.creating\ntasks.register(name)\nwhen (task) {\n    is Copy -> task is Sync\n}",
            ),
            (
                "build.gradle.kts",
                "\"extra\"(\"org.x:lib:1.0\")\nadd(\"extra\", \"org.x:lib:1.0\")\nadd(\"implementation\")\nnames.add(\"implementation\", \"org.x:lib:1.0\")\nimplementation\napi { }",
            ),
            (
                "build.gradle",
                "configurations {\n    implementation { transitive = false }\n    api.extendsFrom(shared)\n}\next.api = 'org.x:lib:1.0'\napiVersion 'org.x:lib:1.0'",
            ),
            (
                "build.gradle",
                "pom { developers { developer { id 'ada' } } }\ntasks.matching { task -> task instanceof Copy }\ntasks.all { task ->\n    task.enabled = false\n    println task\n    'docs'.length()\n}\ntask.dependsOn 'docs'",
            ),
        ] {
            assert_eq!(declared(file, source, true), [""; 0], "{source}");
        }
    }

    /// Issue #309: an entity is on the line its statement starts on, and that
    /// line is its docstring.
    #[test]
    fn an_entity_is_on_the_line_its_statement_starts_on() {
        for (file, source, expected) in [
            (
                "core/build.gradle.kts",
                "plugins {\n    id(\"org.x.lib\")\n        .version(\"1.0\")\n}\n\ndependencies {\n    /* pinned */ api(\n        \"org.x:lib:1.0\", // used by \"it's\"\n    )\n}\n\nval docs =\n    tasks.register<Copy>(\"docs\") {\n        dependsOn(tasks.register(\"site\"))\n    }\n\ntasks\n    .register(\"last\")\n",
                &[
                    "2 build_plugin org.x.lib",
                    "7 build_dependency api:org.x:lib:1.0",
                    "12 build_task docs",
                    "14 build_task site",
                    "17 build_task last",
                ][..],
            ),
            (
                "core/build.gradle",
                "dependencies {\n    api group: 'org.x',\n        name: 'lib'\n    implementation 'org.x:a:1.0',\n        'org.x:b:1.0'\n    implementation([group: 'org.x', name: 'c'], [group: 'org.x', name: 'd'])\n}\ndef docs = tasks.register('docs') {\n    dependsOn 'site'\n}",
                &[
                    "2 build_dependency api:org.x:lib",
                    "4 build_dependency implementation:org.x:a:1.0",
                    "4 build_dependency implementation:org.x:b:1.0",
                    "6 build_dependency implementation:org.x:c",
                    "6 build_dependency implementation:org.x:d",
                    "8 build_task docs",
                ],
            ),
        ] {
            let mut found = declared(file, source, true);
            found.sort_by_key(|entity| {
                let line = entity.split(' ').next().unwrap().parse::<usize>().unwrap();
                (line, entity.clone())
            });
            assert_eq!(found, expected, "{source}");
            let lines: Vec<&str> = source.lines().map(str::trim).collect();
            for entity in extract_entities_gradle(source, file, "test-repo", &Catalog) {
                if entity.kind != EntityKind::ProjectIdentity {
                    assert_eq!(
                        entity.docstring.as_deref(),
                        Some(lines[entity.start_line - 1])
                    );
                    assert_eq!(entity.end_line, entity.start_line);
                }
            }
        }
    }

    /// A statement of thousands of words is read in one go, and no entity keeps
    /// the whole of a long line.
    #[test]
    fn a_long_statement_is_read_once() {
        for (start, repeated, count) in [
            ("", "task a ", 0),
            ("", "tasks.register 'a', ", 50_000),
            ("b = ", "tasks.creating + ", 0),
            ("api ", "'a:b:1', ", 50_000),
        ] {
            let source = format!("{start}{}", repeated.repeat(50_000));
            let entities = extract_entities_gradle(&source, "build.gradle", "test-repo", &Alone);
            assert_eq!(entities.len(), 1 + count, "{repeated}");
            for entity in entities {
                assert!(entity.docstring.unwrap().len() <= MAX_WRITTEN_CHARS);
            }
        }
    }

    #[test]
    fn a_kotlin_build_file_has_the_identity_a_groovy_one_has() {
        let source = "group = \"org.qa\"\nversion = \"1.0\"\n";
        let identity = |file: &str| {
            let entities = extract_entities_gradle(source, file, "test-repo", &Alone);
            let identity = entities.first()?;
            assert_eq!(identity.kind, EntityKind::ProjectIdentity);
            assert_eq!(identity.language, "gradle");
            Some((identity.fqn.clone(), identity.signature.clone()?))
        };
        let expected = (
            "gradle:org.qa:core".to_string(),
            "version: 1.0, build_system: gradle".to_string(),
        );
        assert_eq!(identity("core/build.gradle"), Some(expected.clone()));
        assert_eq!(identity("core/build.gradle.kts"), Some(expected));
    }

    /// Issue #309: what sets the group and the version of a project is the same
    /// in Kotlin.
    #[test]
    fn a_kotlin_project_has_the_group_no_other_block_sets() {
        const OWN: &str = "\ngroup = \"org.qa\"\nversion = \"1.0\"\n";
        const SET: &str = "{\n    group = \"docs\"\n    version = \"9\"\n}";
        for block in [
            format!("tasks.register(\"manual\") {SET}"),
            format!("tasks.register<Copy>(\"manual\") {SET}"),
            format!("val manual by tasks.registering(Copy::class) {SET}"),
            format!("tasks {{ test {SET} }}"),
            format!(
                "publishing {{ publications {{ create<MavenPublication>(\"maven\") {SET} }} }}"
            ),
            format!("project(\":docs\") {SET}"),
            format!("subprojects {SET}"),
            format!("configure<PublishingExtension> {SET}"),
            format!("fun publish() {SET}"),
            format!("object Release {SET}"),
            format!("val text = \"\"\"\n{SET}\"\"\""),
            format!("/* /* nested */ {SET} */"),
            "val group = \"docs\"\nval version by extra(\"9\")".to_string(),
            "plugins {\n    id(\"org.x\") version \"9\"\n}".to_string(),
        ] {
            for source in [format!("{block}{OWN}"), format!("{OWN}{block}")] {
                let found = coordinates_in("app/build.gradle.kts", &source);
                assert_eq!(found, ["org.qa", "1.0"], "{source}");
            }
        }
        for source in [
            format!("allprojects {{{OWN}}}"),
            format!("configure(allprojects) {{{OWN}}}"),
            format!("if (release) {{{OWN}}} else {{\n    version = \"1.0-SNAPSHOT\"\n}}"),
            format!("subprojects {{{OWN}}}"),
            "`group` = \"org.qa\"; version = \"\"\"1.0\"\"\" // \"2.0\"".to_string(),
        ] {
            let found = coordinates_in("app/build.gradle.kts", &source);
            assert_eq!(found, ["org.qa", "1.0"], "{source}");
        }
    }

    /// The group and the version of the project of `source`.
    fn coordinates(source: &str) -> [String; 2] {
        coordinates_in("app/build.gradle", source)
    }

    /// The same for the build file `file`.
    fn coordinates_in(file: &str, source: &str) -> [String; 2] {
        let entities = extract_entities_gradle(source, file, "test-repo", &Alone);
        let group = entities[0].name.strip_suffix(":app").unwrap();
        let signature = entities[0].signature.as_deref().unwrap();
        let version = signature
            .strip_prefix("version: ")
            .and_then(|rest| rest.strip_suffix(", build_system: gradle"));
        [group.to_string(), version.unwrap().to_string()]
    }
}
