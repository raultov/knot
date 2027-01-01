use super::groovy::{Language, without_comments};
use crate::models::{EntityKind, ParsedEntity};
use crate::pipeline::parser::utils::leading_string_literal;

pub(crate) fn extract_entities_jenkins(
    source: &str,
    file_path: &str,
    repo_name: &str,
) -> Vec<ParsedEntity> {
    let mut entities = Vec::new();
    // As in a Gradle file, what a comment holds declares nothing (issue #263).
    let code = without_comments(source, Language::Groovy);

    for (line_idx, (line, code)) in source.lines().zip(code.lines()).enumerate() {
        let line_num = line_idx + 1;
        let trimmed = line.trim();
        let code = code.trim();

        if code.is_empty() {
            continue;
        }

        if let Some(stage) = try_extract_jenkins_stage(code) {
            entities.push(ParsedEntity::new(
                &stage,
                EntityKind::PipelineStage,
                &stage,
                None,
                Some(trimmed.to_string()),
                "jenkinsfile",
                file_path,
                line_num,
                line_num,
                None,
                repo_name,
            ));
            continue;
        }

        if let Some(step) = try_extract_jenkins_step(code) {
            entities.push(ParsedEntity::new(
                &step,
                EntityKind::PipelineStep,
                &step,
                None,
                Some(trimmed.to_string()),
                "jenkinsfile",
                file_path,
                line_num,
                line_num,
                None,
                repo_name,
            ));
        }
    }

    entities
}

/// What follows the word `keyword` at the start of `line`: `'arg'` or
/// `('arg')`. `None` when `line` starts with another word.
fn after_keyword<'a>(line: &'a str, keyword: &str) -> Option<&'a str> {
    line.strip_prefix(keyword)
        .filter(|rest| rest.starts_with(|c: char| c == '(' || c.is_whitespace()))
        .map(str::trim_start)
}

/// `stage('Build')`, `stage("Build")`, with or without parentheses.
fn try_extract_jenkins_stage(line: &str) -> Option<String> {
    let rest = after_keyword(line.trim(), "stage")?;
    let name = leading_string_literal(rest.strip_prefix('(').unwrap_or(rest))?;
    Some(format!("stage: {}", name))
}

fn try_extract_jenkins_step(line: &str) -> Option<String> {
    let line = line.trim();
    let commands = ["sh", "bat", "echo", "dir", "checkout", "withCredentials"];

    for cmd in &commands {
        let Some(rest) = after_keyword(line, cmd) else {
            continue;
        };
        // `cmd 'arg'`, `cmd "arg"`, `cmd('arg')`.
        let argument = rest.strip_prefix('(');
        if let Some(quoted) = leading_string_literal(argument.unwrap_or(rest)) {
            return Some(format!("{}: {}", cmd, quoted));
        }
        // `cmd(...)` with any other argument (e.g., withCredentials([...]))
        if let Some(argument) = argument {
            let truncated: String = argument.chars().take(60).collect();
            return Some(format!("{}: {}", cmd, truncated));
        }
        // Fallback: take first word as argument (e.g., checkout scm)
        let arg: String = rest
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != '{' && *c != '(')
            .collect();
        if !arg.is_empty() {
            return Some(format!("{}: {}", cmd, arg));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_jenkins_stage_simple() {
        let line = "stage('Build') {";
        let result = try_extract_jenkins_stage(line);
        assert_eq!(result, Some("stage: Build".to_string()));
    }

    #[test]
    fn test_extract_jenkins_stage_with_spaces() {
        let line = "stage('Deploy to Production') {";
        let result = try_extract_jenkins_stage(line);
        assert_eq!(result, Some("stage: Deploy to Production".to_string()));
    }

    #[test]
    fn test_extract_jenkins_step_sh() {
        let line = "sh 'mvn clean compile'";
        let result = try_extract_jenkins_step(line);
        assert_eq!(result, Some("sh: mvn clean compile".to_string()));
    }

    #[test]
    fn test_extract_jenkins_step_echo() {
        let line = "echo 'Build completed'";
        let result = try_extract_jenkins_step(line);
        assert_eq!(result, Some("echo: Build completed".to_string()));
    }

    #[test]
    fn test_extract_jenkins_step_dir() {
        let line = "dir('reports') {";
        let result = try_extract_jenkins_step(line);
        assert!(result.is_some());
        assert!(result.unwrap().starts_with("dir:"));
    }

    #[test]
    fn test_extract_jenkins_step_checkout() {
        let line = "checkout scm";
        let result = try_extract_jenkins_step(line);
        assert_eq!(result, Some("checkout: scm".to_string()));
    }

    #[test]
    fn test_extract_jenkins_step_with_credentials() {
        let line = "withCredentials([string(credentialsId: 'prod-token', variable: 'TOKEN')]) {";
        let result = try_extract_jenkins_step(line);
        assert!(result.is_some());
        assert!(result.unwrap().starts_with("withCredentials:"));
    }

    /// Issue #183: double quotes and parentheses read as single quotes do.
    #[test]
    fn test_quote_styles_and_parentheses_are_alike() {
        for line in [
            "stage('Build all') {",
            "stage(\"Build all\") {",
            "stage ('Build all') {",
            "stage \"Build all\"",
        ] {
            assert_eq!(
                try_extract_jenkins_stage(line).as_deref(),
                Some("stage: Build all"),
                "{line}"
            );
        }
        for (line, expected) in [
            ("sh \"./gradlew build\"", "sh: ./gradlew build"),
            ("sh('./gradlew build')", "sh: ./gradlew build"),
            ("sh(\"./gradlew build\")", "sh: ./gradlew build"),
            (r#"sh "echo \"hi\" there""#, r#"sh: echo "hi" there"#),
            ("sh '''make all'''", "sh: make all"),
            ("dir(\"reports\") {", "dir: reports"),
            ("echo \"it's done\"", "echo: it's done"),
            // A script opened on this line and closed on another one.
            ("sh \"\"\"", "sh: \"\"\""),
        ] {
            assert_eq!(
                try_extract_jenkins_step(line).as_deref(),
                Some(expected),
                "{line}"
            );
        }
        assert!(try_extract_jenkins_stage("stages {").is_none());
        assert!(try_extract_jenkins_step("shell \"x\"").is_none());
    }

    #[test]
    fn test_not_a_jenkins_step() {
        assert!(try_extract_jenkins_step("node {").is_none());
        assert!(try_extract_jenkins_step("pipeline {").is_none());
        assert!(try_extract_jenkins_step("stages {").is_none());
        assert!(try_extract_jenkins_step("steps {").is_none());
    }

    #[test]
    fn test_full_jenkinsfile_extraction() {
        let source = r#"pipeline {
    stages {
        stage('Checkout') {
            steps {
                checkout scm
                echo 'Repository cloned'
            }
        }
        stage('Build') {
            steps {
                sh 'mvn compile'
                echo 'Build done'
            }
        }
        stage('Deploy') {
            steps {
                sh 'deploy.sh'
            }
        }
    }
}"#;
        let entities = extract_entities_jenkins(source, "Jenkinsfile", "test-repo");

        // All entities: 3 stages + 5 steps = 8
        let stages: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::PipelineStage)
            .collect();
        let steps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::PipelineStep)
            .collect();

        assert_eq!(stages.len(), 3);
        assert!(stages.iter().any(|s| s.name == "stage: Checkout"));
        assert!(stages.iter().any(|s| s.name == "stage: Build"));
        assert!(stages.iter().any(|s| s.name == "stage: Deploy"));

        assert_eq!(steps.len(), 5);
        assert!(steps.iter().any(|s| s.name == "sh: mvn compile"));
        assert!(steps.iter().any(|s| s.name == "sh: deploy.sh"));
        assert!(steps.iter().any(|s| s.name.starts_with("echo:")));

        // Repo name preserved
        assert!(entities.iter().all(|e| e.repo_name == "test-repo"));
        // File path preserved
        assert!(entities.iter().all(|e| e.file_path == "Jenkinsfile"));
    }

    #[test]
    fn what_a_comment_holds_declares_nothing() {
        let source = r#"pipeline {
    /*
    stage('Old') {
        steps { sh 'old.sh' }
    }
    */
    /* 1 */ stage('Clean') {
        // echo 'no'
        sh 'rm -rf build/*' // all of it
        echo 'done' /*
        echo 'no' */
    }
}"#;
        let entities = extract_entities_jenkins(source, "Jenkinsfile", "test-repo");
        let found: Vec<(&str, usize)> = entities
            .iter()
            .map(|e| (e.name.as_str(), e.start_line))
            .collect();
        assert_eq!(
            found,
            [
                ("stage: Clean", 7),
                ("sh: rm -rf build/*", 9),
                ("echo: done", 10),
            ]
        );
    }

    #[test]
    fn test_jenkinsfile_mixed_with_gradle_entities() {
        // A Jenkinsfile should ideally only have pipeline entities
        let source = r#"pipeline {
    stages {
        stage('Test') {
            steps {
                sh 'run tests'
            }
        }
    }
}"#;
        let entities = extract_entities_jenkins(source, "Jenkinsfile", "test-repo");
        assert_eq!(entities.len(), 2); // One stage, one step

        assert_eq!(entities[0].kind, EntityKind::PipelineStage);
        assert_eq!(entities[0].name, "stage: Test");
        assert_eq!(entities[1].kind, EntityKind::PipelineStep);
        assert_eq!(entities[1].name, "sh: run tests");
    }
}
