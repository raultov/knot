use super::yaml::{key_to_string, parse_with_key_texts};
use crate::models::{EntityKind, ParsedEntity, ReferenceIntent};
use crate::pipeline::files::read_source;
use crate::pipeline::parser::key_path::KeyPath;
use crate::pipeline::parser::run_files::nearest_file;
use crate::pipeline::parser::utils::truncate_string;
use std::path::{Path, PathBuf};

/// Maximum depth for values.yaml tree walking.
const MAX_DEPTH: usize = 10;

/// Where the chart of a values file or template was looked for.
pub(crate) struct ChartLookup {
    /// The nearest `Chart.yaml` above the file the run may read.
    pub(crate) chart_yaml: Option<PathBuf>,
    /// Every candidate looked at, nearest first, the one found last.
    pub(crate) looked_at: Vec<PathBuf>,
}

impl ChartLookup {
    /// The chart's `name`, else the name of the directory of `file`.
    pub(crate) fn name(&self, file: &Path) -> String {
        self.chart_yaml
            .as_deref()
            .and_then(|chart_yaml| read_source(chart_yaml).ok())
            .and_then(|source| serde_yaml::from_str::<serde_yaml::Value>(&source).ok())
            .and_then(|yaml| yaml.get("name")?.as_str().map(str::to_string))
            .or_else(|| Some(file.parent()?.file_name()?.to_str()?.to_string()))
            .unwrap_or_else(|| "unknown".to_string())
    }
}

/// Look for the `Chart.yaml` of `file` (absolute) in its directory and each
/// one above it up to `repo_root`, never beyond: the first one `readable`
/// accepts. The caller passes the run's discovery listing, so a gitignored
/// or symlinked `Chart.yaml` counts as absent (issue #108).
pub(crate) fn find_chart_yaml(
    file: &Path,
    repo_root: &Path,
    readable: &dyn Fn(&Path) -> bool,
) -> ChartLookup {
    let dir = file.parent().unwrap_or(file);
    let (chart_yaml, looked_at) = nearest_file(dir, repo_root, "Chart.yaml", readable);
    ChartLookup {
        chart_yaml,
        looked_at,
    }
}

pub(crate) fn extract_chart_yaml(
    source: &str,
    file_path: &str,
    repo_name: &str,
) -> Vec<ParsedEntity> {
    let mut entities = Vec::new();

    let yaml: serde_yaml::Value = match serde_yaml::from_str(source) {
        Ok(v) => v,
        Err(_) => return entities,
    };

    let chart_name = yaml
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let version = yaml
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("0.0.0");
    let app_version = yaml
        .get("appVersion")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let description = yaml.get("description").and_then(|v| v.as_str());
    let chart_type = yaml
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("application");

    let fqn = format!("helm:{}:{}", chart_name, version);

    let mut entity = ParsedEntity::new(
        chart_name,
        EntityKind::HelmChart,
        &fqn,
        Some(format!("appVersion: {}, type: {}", app_version, chart_type)),
        description.map(|d| d.to_string()),
        "helm",
        file_path,
        1,
        1,
        None,
        repo_name,
    );
    entity.embed_text = format!("Helm chart: {} v{}", chart_name, version);
    entities.push(entity);

    // Extract chart dependencies as BuildDependency
    if let Some(deps) = yaml.get("dependencies").and_then(|v| v.as_sequence()) {
        for dep in deps {
            if let (Some(dep_name), Some(dep_ver)) = (
                dep.get("name").and_then(|v| v.as_str()),
                dep.get("version").and_then(|v| v.as_str()),
            ) {
                let dep_fqn = format!("helm:{}:{}", dep_name, dep_ver);
                entities.push(ParsedEntity::new(
                    dep_name,
                    EntityKind::BuildDependency,
                    &dep_fqn,
                    Some(format!("scope: helm, version: {}", dep_ver)),
                    Some(format!("Helm chart dependency: {}:{}", dep_name, dep_ver)),
                    "helm",
                    file_path,
                    1,
                    1,
                    None,
                    repo_name,
                ));
            }
        }
    }

    entities
}

pub(crate) fn extract_values_yaml(
    source: &str,
    file_path: &str,
    repo_name: &str,
    chart_name: &str,
) -> Vec<ParsedEntity> {
    let mut entities = Vec::new();

    let Ok(value) = parse_with_key_texts(source) else {
        return entities;
    };

    walk_helm_values(
        &KeyPath::default(),
        &value,
        0,
        file_path,
        repo_name,
        chart_name,
        &mut entities,
    );

    entities
}

#[expect(
    clippy::too_many_arguments,
    reason = "function is verbose but correct — extraction deferred"
)]
fn walk_helm_values(
    path: &KeyPath,
    value: &serde_yaml::Value,
    depth: usize,
    file_path: &str,
    repo_name: &str,
    chart_name: &str,
    entities: &mut Vec<ParsedEntity>,
) {
    if depth > MAX_DEPTH {
        return;
    }

    match value {
        serde_yaml::Value::Mapping(map) => {
            for (key, val) in map {
                walk_helm_values(
                    &path.member(&key_to_string(key)),
                    val,
                    depth + 1,
                    file_path,
                    repo_name,
                    chart_name,
                    entities,
                );
            }
        }
        serde_yaml::Value::Sequence(seq) => {
            for (i, item) in seq.iter().enumerate() {
                walk_helm_values(
                    &path.item(i),
                    item,
                    depth + 1,
                    file_path,
                    repo_name,
                    chart_name,
                    entities,
                );
            }
        }
        _ => {
            let val_str = helm_value_to_string(value);
            let (prefix, name) = (path.as_str(), path.name());
            let fqn = format!("helm:values.{}.{}", chart_name, prefix);
            let signature = truncate_string(&val_str, 200);

            let mut entity = ParsedEntity::new(
                name,
                EntityKind::HelmValue,
                &fqn,
                Some(signature),
                Some(format!("Helm value: {} = {}", prefix, val_str)),
                "helm",
                file_path,
                1,
                1,
                None,
                repo_name,
            );
            entity.embed_text = format!("{} = {}", prefix, val_str);
            entities.push(entity);
        }
    }
}

fn helm_value_to_string(value: &serde_yaml::Value) -> String {
    match value {
        serde_yaml::Value::Null => "null".to_string(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        serde_yaml::Value::Number(n) => n.to_string(),
        serde_yaml::Value::String(s) => s.clone(),
        _ => "[complex]".to_string(),
    }
}

pub(crate) fn extract_helm_template(
    source: &str,
    file_path: &str,
    repo_name: &str,
    chart_name: &str,
) -> Vec<ParsedEntity> {
    let mut entities = Vec::new();
    let mut seen_vars: std::collections::HashSet<String> = std::collections::HashSet::new();

    // Find all Go template expressions {{ ... }}
    let mut i = 0;
    let bytes = source.as_bytes();
    while i + 1 < bytes.len() {
        if bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let start = i + 2;
            // Skip optional dash or whitespace after opening braces
            let content_start = if bytes.get(start).copied() == Some(b'-') {
                start + 1
            } else {
                start
            };
            if let Some(end) = source[content_start..].find("}}") {
                let action = &source[content_start..content_start + end];
                extract_template_refs(
                    without_trim_marker(action),
                    file_path,
                    repo_name,
                    chart_name,
                    &mut entities,
                    &mut seen_vars,
                );
                i = content_start + end + 2;
            } else {
                i += 2;
            }
        } else {
            i += 1;
        }
    }

    entities
}

/// What an `action` of a Go template holds, without the `-` that trims the
/// text after it (`{{ .Values.port -}}`): one that follows a space (issue
/// #317).
fn without_trim_marker(action: &str) -> &str {
    let content = action.strip_suffix('-');
    let content = content.filter(|content| content.ends_with(char::is_whitespace));
    content.unwrap_or(action).trim()
}

fn values_ref_parts(content: &str, chart_name: &str) -> (String, String, String) {
    let var_path = content.trim();
    let segments: Vec<&str> = var_path
        .split('|')
        .next()
        .unwrap_or(var_path)
        .trim()
        .split('.')
        .collect();
    let full_path = if !segments.is_empty() {
        segments.join(".")
    } else {
        var_path.to_string()
    };
    let last_seg = segments.last().copied().unwrap_or(&full_path);
    let fqn = format!("helm:template:{}.Values.{}", chart_name, full_path);
    let dedup_key = format!(".Values.{}", full_path);
    (last_seg.to_string(), fqn, dedup_key)
}

fn scoped_var_ref_parts(content: &str, scope: &str, chart_name: &str) -> (String, String, String) {
    let var_name = content.trim();
    let var_name = var_name.split('|').next().unwrap_or(var_name).trim();
    let name = var_name.rsplit('.').next().unwrap_or(var_name);
    let fqn = format!("helm:template:{}{}.{}", chart_name, scope, var_name);
    let dedup_key = format!("{}.{}", scope, var_name);
    (name.to_string(), fqn, dedup_key)
}

#[expect(
    clippy::too_many_arguments,
    reason = "function is verbose but correct — extraction deferred"
)]
fn extract_template_refs(
    content: &str,
    file_path: &str,
    repo_name: &str,
    chart_name: &str,
    entities: &mut Vec<ParsedEntity>,
    seen_vars: &mut std::collections::HashSet<String>,
) {
    // .Values.X.Y
    if let Some(var_path) = content.strip_prefix(".Values.") {
        let (last_seg, fqn, dedup_key) = values_ref_parts(var_path, chart_name);

        if seen_vars.insert(dedup_key.clone()) {
            let mut entity = ParsedEntity::new(
                &last_seg,
                EntityKind::HelmTemplateVar,
                &fqn,
                None,
                Some(format!("Helm template variable: {}", dedup_key)),
                "helm",
                file_path,
                1,
                1,
                None,
                repo_name,
            );
            entity.embed_text = dedup_key.clone();
            entity
                .reference_intents
                .push(ReferenceIntent::ValueReference {
                    value_name: last_seg,
                    line: 1,
                });
            entities.push(entity);
        }
    } else if let Some(var_name) = content.strip_prefix(".Release.") {
        let (name, fqn, dedup_key) = scoped_var_ref_parts(var_name, ".Release", chart_name);

        if seen_vars.insert(dedup_key.clone()) {
            let mut entity = ParsedEntity::new(
                &name,
                EntityKind::HelmTemplateVar,
                &fqn,
                None,
                Some(format!("Helm template variable: {}", dedup_key)),
                "helm",
                file_path,
                1,
                1,
                None,
                repo_name,
            );
            entity.embed_text = dedup_key;
            entities.push(entity);
        }
    } else if let Some(var_name) = content.strip_prefix(".Chart.") {
        let (name, fqn, dedup_key) = scoped_var_ref_parts(var_name, ".Chart", chart_name);

        if seen_vars.insert(dedup_key.clone()) {
            let mut entity = ParsedEntity::new(
                &name,
                EntityKind::HelmTemplateVar,
                &fqn,
                None,
                Some(format!("Helm template variable: {}", dedup_key)),
                "helm",
                file_path,
                1,
                1,
                None,
                repo_name,
            );
            entity.embed_text = dedup_key;
            entities.push(entity);
        }
    } else if let Some(include_name) = content
        .strip_prefix("include \"")
        .and_then(|s| s.split('"').next())
    {
        let dedup_key = format!("include:{}", include_name);
        if seen_vars.insert(dedup_key) {
            let mut entity = ParsedEntity::new(
                include_name,
                EntityKind::HelmTemplateVar,
                format!("helm:template:{}.include.{}", chart_name, include_name),
                None,
                Some(format!("Helm include: {}", include_name)),
                "helm",
                file_path,
                1,
                1,
                None,
                repo_name,
            );
            entity.embed_text = format!("include \"{}\"", include_name);
            entities.push(entity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue #108: the chart of a values file is the nearest `Chart.yaml`
    /// the run may read, looked for up to the repository root and never
    /// above it; one it may not read (gitignored, a symlink) counts as
    /// absent.
    #[test]
    fn test_find_chart_yaml_stays_in_the_repository_and_in_the_listing() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("outer/repo");
        let chart_dir = repo.join("charts/app");
        std::fs::create_dir_all(chart_dir.join("templates")).unwrap();
        let write_chart = |dir: &Path, name: &str| {
            let path = dir.join("Chart.yaml");
            std::fs::write(&path, format!("apiVersion: v2\nname: {name}\n")).unwrap();
            path
        };
        let above = write_chart(&tmp.path().join("outer"), "parentmarker");
        let nearest = write_chart(&chart_dir, "ignoredmarker");
        let root = write_chart(&repo, "rootchart");
        let values = chart_dir.join("values.yaml");

        // Everything is listed: the nearest one names the chart.
        let found = find_chart_yaml(&values, &repo, &|_| true);
        assert_eq!(found.chart_yaml.as_deref(), Some(nearest.as_path()));
        assert_eq!(found.looked_at, vec![nearest.clone()]);
        assert_eq!(found.name(&values), "ignoredmarker");

        // The nearest one is not listed: the lookup goes on up the tree.
        let found = find_chart_yaml(&values, &repo, &|path| path == root);
        assert_eq!(found.chart_yaml.as_deref(), Some(root.as_path()));
        assert_eq!(
            found.looked_at,
            vec![
                nearest.clone(),
                repo.join("charts/Chart.yaml"),
                root.clone()
            ]
        );
        assert_eq!(found.name(&values), "rootchart");

        // None is listed: the one above the repository is never looked at,
        // and the directory names the chart.
        let found = find_chart_yaml(&values, &repo, &|path| path == above);
        assert_eq!(found.chart_yaml, None);
        assert_eq!(found.looked_at.len(), 3);
        assert!(!found.looked_at.contains(&above));
        assert_eq!(found.name(&values), "app");
    }

    #[test]
    fn test_parse_chart_yaml() {
        let source = r#"
apiVersion: v2
name: my-app
version: 1.2.3
appVersion: 2.0.0
description: A test Helm chart
type: application
"#;
        let entities = extract_chart_yaml(source, "Chart.yaml", "test-repo");
        let charts: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::HelmChart)
            .collect();
        assert_eq!(charts.len(), 1);
        assert_eq!(charts[0].name, "my-app");
        assert_eq!(charts[0].fqn, "helm:my-app:1.2.3");
        assert!(charts[0].signature.as_ref().unwrap().contains("2.0.0"));
        assert!(
            charts[0]
                .docstring
                .as_ref()
                .unwrap()
                .contains("test Helm chart")
        );
    }

    #[test]
    fn test_parse_chart_dependencies() {
        let source = r#"
apiVersion: v2
name: parent-chart
version: 1.0.0
dependencies:
  - name: redis
    version: 17.0.0
  - name: postgresql
    version: 12.0.0
"#;
        let entities = extract_chart_yaml(source, "Chart.yaml", "test-repo");
        let deps: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::BuildDependency)
            .collect();
        assert_eq!(deps.len(), 2);
        assert!(deps.iter().any(|d| d.name == "redis"));
        assert!(deps.iter().any(|d| d.name == "postgresql"));
    }

    #[test]
    fn test_parse_values_yaml() {
        let source = r#"
replicaCount: 3
image:
  repository: nginx
  tag: "1.21"
service:
  type: ClusterIP
  port: 80
"#;
        let entities = extract_values_yaml(source, "values.yaml", "test-repo", "my-chart");
        let vals: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::HelmValue)
            .collect();
        assert_eq!(vals.len(), 5);
        assert!(vals.iter().any(|v| v.name == "replicaCount"));
        assert!(vals.iter().any(|v| v.name == "repository"));
        assert!(vals.iter().any(|v| v.name == "tag"));
    }

    /// Issue #233: keys that are no strings were all named `?`, so those of
    /// a mapping could not be told apart.
    #[test]
    fn test_values_yaml_keys_keep_their_text() {
        let source = "pages:\n  404: missing\n  500: broken\nflags:\n  0x1F: a\n  True: b\n";
        let entities = extract_values_yaml(source, "values.yaml", "test-repo", "my-chart");
        let fqns: Vec<&str> = entities.iter().map(|e| e.fqn.as_str()).collect();
        assert_eq!(
            fqns,
            [
                "helm:values.my-chart.pages.404",
                "helm:values.my-chart.pages.500",
                "helm:values.my-chart.flags.0x1F",
                "helm:values.my-chart.flags.True",
            ]
        );
    }

    #[test]
    fn test_parse_template_variables() {
        let source = r#"
apiVersion: apps/v1
kind: Deployment
metadata:
  name: {{ .Values.appName }}
spec:
  replicas: {{ .Values.replicaCount }}
  template:
    spec:
      containers:
        - image: {{ .Values.image.repository }}:{{ .Values.image.tag }}
          env:
            - name: RELEASE
              value: {{ .Release.Name }}
"#;
        let entities =
            extract_helm_template(source, "templates/deployment.yaml", "test-repo", "my-chart");
        let vars: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::HelmTemplateVar)
            .collect();
        // appName, replicaCount, repository, tag, Name
        assert!(vars.len() >= 4);
        assert!(vars.iter().any(|v| v.name == "appName"));
        assert!(vars.iter().any(|v| v.name == "replicaCount"));
        assert!(vars.iter().any(|v| v.name == "repository"));
        assert!(vars.iter().any(|v| v.name == "tag"));

        let release_var = vars.iter().find(|v| v.name == "Name");
        assert!(release_var.is_some());
    }

    /// Issue #317: the `-` of `-}}` trims the text after the action, and is no
    /// part of the variable, which is the same one with it and without it.
    #[test]
    fn test_trim_marker_is_no_part_of_a_variable() {
        let source = "a: {{ .Values.port -}}\nb: {{- .Values.port }}\nc: {{ .Values.name\t-}}\n\
                      d: {{ .Release.Name -}}\ne: {{- .Chart.Version -}}\n\
                      f: {{ include \"app.labels\" . -}}\ng: {{ .Values.tag | quote -}}\n";
        let variables = extract_helm_template(source, "templates/a.yaml", "test-repo", "app");
        let named: Vec<(&str, &str)> = variables
            .iter()
            .map(|e| (e.name.as_str(), e.fqn.as_str()))
            .collect();
        assert_eq!(
            named,
            [
                ("port", "helm:template:app.Values.port"),
                ("name", "helm:template:app.Values.name"),
                ("Name", "helm:template:app.Release.Name"),
                ("Version", "helm:template:app.Chart.Version"),
                ("app.labels", "helm:template:app.include.app.labels"),
                ("tag", "helm:template:app.Values.tag"),
            ]
        );
    }

    #[test]
    fn test_parse_release_and_chart_references() {
        let source = r#"
metadata:
  labels:
    release: {{ .Release.Name }}
    chart: {{ .Chart.Version }}
"#;
        let entities =
            extract_helm_template(source, "templates/deploy.yaml", "test-repo", "my-chart");
        let vars: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::HelmTemplateVar)
            .collect();
        assert!(vars.iter().any(|v| v.name == "Name"));
        assert!(vars.iter().any(|v| v.name == "Version"));
    }
}
