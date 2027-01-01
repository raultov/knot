use super::yaml::{YamlDocument, yaml_documents};
use crate::models::{EntityKind, ParsedEntity, ReferenceIntent};

/// The Kubernetes resources among the documents of `source`: those with an
/// `apiVersion` and a `kind`.
fn k8s_resources(source: &str) -> impl Iterator<Item = (YamlDocument<'_>, serde_yaml::Value)> {
    yaml_documents(source).into_iter().filter_map(|document| {
        let yaml = serde_yaml::from_str::<serde_yaml::Value>(document.text).ok()?;
        (yaml.get("apiVersion").is_some() && yaml.get("kind").is_some()).then_some((document, yaml))
    })
}

/// Whether `source` is a Kubernetes manifest: one of its documents is a
/// resource. A multi-document manifest (`---`) counts like a
/// single-document one (issue #113).
pub(crate) fn is_k8s_manifest(source: &str) -> bool {
    k8s_resources(source).next().is_some()
}

/// One entity per resource of the manifest, at the lines of its document.
pub(crate) fn extract_entities_k8s(
    source: &str,
    file_path: &str,
    repo_name: &str,
) -> Vec<ParsedEntity> {
    k8s_resources(source)
        .filter_map(|(document, yaml)| {
            let kind_str = yaml.get("kind")?.as_str()?;
            extract_single_k8s_resource(
                &yaml,
                &document,
                file_path,
                repo_name,
                map_k8s_kind(kind_str),
            )
        })
        .collect()
}

fn map_k8s_kind(kind: &str) -> EntityKind {
    match kind {
        "Deployment" => EntityKind::K8sDeployment,
        "Service" => EntityKind::K8sService,
        "ConfigMap" => EntityKind::K8sConfigMap,
        "Secret" => EntityKind::K8sSecret,
        "Ingress" => EntityKind::K8sIngress,
        "Namespace" => EntityKind::K8sNamespace,
        _ => EntityKind::K8sResource,
    }
}

fn extract_single_k8s_resource(
    yaml: &serde_yaml::Value,
    document: &YamlDocument<'_>,
    file_path: &str,
    repo_name: &str,
    entity_kind: EntityKind,
) -> Option<ParsedEntity> {
    let kind_str = yaml.get("kind").and_then(|v| v.as_str()).unwrap_or("?");
    let metadata = yaml.get("metadata");

    let meta_name = metadata
        .and_then(|m| m.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("unnamed");
    let namespace = metadata
        .and_then(|m| m.get("namespace"))
        .and_then(|v| v.as_str())
        .unwrap_or("default");
    let api_version = yaml
        .get("apiVersion")
        .and_then(|v| v.as_str())
        .unwrap_or("?");

    let name = format!("{} {}", kind_str, meta_name);
    let fqn = format!("k8s:{}/{}/{}", namespace, kind_str, meta_name);

    let mut signature = format!("apiVersion: {}", api_version);

    if let Some(labels) = metadata
        .and_then(|m| m.get("labels"))
        .and_then(|v| v.as_mapping())
    {
        let label_parts: Vec<String> = labels
            .iter()
            .filter_map(|(k, v)| Some(format!("{}={}", k.as_str()?, v.as_str().unwrap_or("?"))))
            .collect();
        if !label_parts.is_empty() {
            signature.push_str(&format!(", labels: [{}]", label_parts.join(", ")));
        }
    }

    let docstring = k8s_spec_summary(yaml);

    let inline_comments = metadata
        .and_then(|m| m.get("annotations"))
        .and_then(|v| v.as_mapping())
        .map(|annotations| {
            annotations
                .iter()
                .filter_map(|(k, v)| Some(format!("{}={}", k.as_str()?, v.as_str().unwrap_or("?"))))
                .collect()
        })
        .unwrap_or_default();

    let mut reference_intents = Vec::new();

    extract_k8s_references(yaml, namespace, &mut reference_intents);

    let mut entity = ParsedEntity::new(
        &name,
        entity_kind,
        &fqn,
        Some(signature),
        docstring,
        "yaml",
        file_path,
        document.start_line,
        document.end_line,
        None,
        repo_name,
    );
    entity.inline_comments = inline_comments;
    entity.reference_intents = reference_intents;
    Some(entity)
}

fn yaml_path<'a>(v: &'a serde_yaml::Value, path: &[&str]) -> Option<&'a serde_yaml::Value> {
    let mut curr = v;
    for key in path {
        curr = curr.get(*key)?;
    }
    Some(curr)
}

fn yaml_seq<'a>(v: &'a serde_yaml::Value, key: &str) -> &'a [serde_yaml::Value] {
    v.get(key)
        .and_then(|seq| seq.as_sequence())
        .map(|s| s.as_slice())
        .unwrap_or(&[])
}

fn yaml_str<'a>(v: &'a serde_yaml::Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|val| val.as_str())
}

/// What `yaml` says of its pods: in the template of a workload, in that of the
/// jobs a CronJob makes, or in the Pod itself (issue #314).
fn pod_spec(yaml: &serde_yaml::Value) -> Option<&serde_yaml::Value> {
    let is_pod = yaml_str(yaml, "kind") == Some("Pod");
    yaml_path(yaml, &["spec", "template", "spec"])
        .or_else(|| yaml_path(yaml, &["spec", "jobTemplate", "spec", "template", "spec"]))
        .or_else(|| yaml.get("spec").filter(|_| is_pod))
}

fn push_container_summaries(pod_spec: &serde_yaml::Value, parts: &mut Vec<String>) {
    for container in yaml_seq(pod_spec, "containers") {
        if let (Some(name), Some(image)) =
            (yaml_str(container, "name"), yaml_str(container, "image"))
        {
            parts.push(format!("container: {} ({})", name, image));
        }
    }
}

fn push_port_summaries(spec: &serde_yaml::Value, parts: &mut Vec<String>) {
    for port in yaml_seq(spec, "ports") {
        if let (Some(p), Some(name)) = (
            port.get("port").and_then(|v| v.as_i64()),
            yaml_str(port, "name"),
        ) {
            parts.push(format!("port: {} ({})", p, name));
        } else if let Some(p) = port.get("port").and_then(|v| v.as_i64()) {
            parts.push(format!("port: {}", p));
        }
    }
}

fn push_kind_specific_summary(
    yaml: &serde_yaml::Value,
    spec: &serde_yaml::Value,
    parts: &mut Vec<String>,
) {
    if let Some(kind) = yaml_str(yaml, "kind") {
        if kind == "Service"
            && let Some(svc_type) = yaml_str(spec, "type")
        {
            parts.push(format!("type: {}", svc_type));
        }
        if kind == "Ingress" {
            for rule in yaml_seq(spec, "rules") {
                if let Some(host) = yaml_str(rule, "host") {
                    parts.push(format!("host: {}", host));
                }
            }
        }
    }
}

fn k8s_spec_summary(yaml: &serde_yaml::Value) -> Option<String> {
    let spec = yaml.get("spec")?;
    let mut parts = Vec::new();

    if let Some(replicas) = spec.get("replicas").and_then(|v| v.as_i64()) {
        parts.push(format!("replicas: {}", replicas));
    }

    if let Some(pod_spec) = pod_spec(yaml) {
        push_container_summaries(pod_spec, &mut parts);
    }
    push_port_summaries(spec, &mut parts);
    push_kind_specific_summary(yaml, spec, &mut parts);

    (!parts.is_empty()).then(|| parts.join(", "))
}

fn push_container_image_refs(pod_spec: &serde_yaml::Value, intents: &mut Vec<ReferenceIntent>) {
    for container in yaml_seq(pod_spec, "containers") {
        if let Some(image) = yaml_str(container, "image") {
            intents.push(ReferenceIntent::ValueReference {
                value_name: image.to_string(),
                line: 1,
            });
        }
    }
}

/// Prefix of the FQN of a Kubernetes resource: `k8s:<namespace>/<Kind>/<name>`.
pub(crate) const K8S_FQN_PREFIX: &str = "k8s:";

/// A reference to the resource `kind`/`name` of `namespace`, by its FQN:
/// a resource names those of its own namespace (issue #113).
fn resource_ref(namespace: &str, kind: &str, name: &str) -> ReferenceIntent {
    ReferenceIntent::ValueReference {
        value_name: format!("{K8S_FQN_PREFIX}{namespace}/{kind}/{name}"),
        line: 1,
    }
}

fn push_volume_refs(
    pod_spec: &serde_yaml::Value,
    namespace: &str,
    intents: &mut Vec<ReferenceIntent>,
) {
    for volume in yaml_seq(pod_spec, "volumes") {
        push_source_refs(volume, "secretName", namespace, intents);
        if let Some(projected) = volume.get("projected") {
            for source in yaml_seq(projected, "sources") {
                push_source_refs(source, "name", namespace, intents);
            }
        }
    }
}

/// The ConfigMap or the Secret of a volume or of a source of a `projected`
/// one, which writes the name of a Secret under another key (`secret_key`).
fn push_source_refs(
    source: &serde_yaml::Value,
    secret_key: &str,
    namespace: &str,
    intents: &mut Vec<ReferenceIntent>,
) {
    for (field, key, kind) in [
        ("configMap", "name", "ConfigMap"),
        ("secret", secret_key, "Secret"),
    ] {
        if let Some(resource) = source.get(field)
            && let Some(name) = yaml_str(resource, key)
        {
            intents.push(resource_ref(namespace, kind, name));
        }
    }
}

fn push_selector_refs(yaml: &serde_yaml::Value, intents: &mut Vec<ReferenceIntent>) {
    if let Some(selector) = yaml_path(yaml, &["spec", "selector"])
        && let Some(match_labels) = selector.get("matchLabels").and_then(|v| v.as_mapping())
    {
        for (k, v) in match_labels {
            intents.push(ReferenceIntent::ValueReference {
                value_name: format!(
                    "{}={}",
                    k.as_str().unwrap_or("?"),
                    v.as_str().unwrap_or("?")
                ),
                line: 1,
            });
        }
    }
}

fn push_ingress_backend_refs(
    yaml: &serde_yaml::Value,
    namespace: &str,
    intents: &mut Vec<ReferenceIntent>,
) {
    let Some(spec) = yaml.get("spec") else {
        return;
    };
    let rules = yaml_seq(spec, "rules").iter();
    let paths = rules
        .filter_map(|rule| rule.get("http"))
        .flat_map(|http| yaml_seq(http, "paths"));
    let backends = paths.filter_map(|path| path.get("backend"));
    for backend in spec.get("defaultBackend").into_iter().chain(backends) {
        if let Some(service) = backend.get("service")
            && let Some(svc_name) = yaml_str(service, "name")
        {
            intents.push(resource_ref(namespace, "Service", svc_name));
        }
    }
}

fn extract_k8s_references(
    yaml: &serde_yaml::Value,
    namespace: &str,
    intents: &mut Vec<ReferenceIntent>,
) {
    if let Some(pod_spec) = pod_spec(yaml) {
        push_container_image_refs(pod_spec, intents);
        push_volume_refs(pod_spec, namespace, intents);
    }

    push_selector_refs(yaml, intents);
    push_ingress_backend_refs(yaml, namespace, intents);
}

#[cfg(test)]
mod tests {
    use super::*;

    const MULTI_DOCUMENT: &str = "\
---
apiVersion: v1
kind: ConfigMap
metadata:
  name: web-config
  namespace: shop
data:
  a: b
---
# not a resource
note: kept apart
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: web
  namespace: shop
spec:
  template:
    spec:
      volumes:
        - name: cfg
          configMap:
            name: web-config
        - name: tls
          secret:
            secretName: web-tls
---
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: web
spec:
  rules:
    - http:
        paths:
          - backend:
              service:
                name: web-svc
";

    /// What the resource `fqn` of `source` refers to.
    fn references(source: &str, fqn: &str) -> Vec<String> {
        let entities = extract_entities_k8s(source, "all.yaml", "repo");
        let resource = entities.iter().find(|e| e.fqn == fqn).expect("resource");
        let intents = resource.reference_intents.iter();
        intents
            .filter_map(|intent| match intent {
                ReferenceIntent::ValueReference { value_name, .. } => Some(value_name.clone()),
                _ => None,
            })
            .collect()
    }

    /// Issue #113: each resource of a `---`-separated manifest gives its
    /// entity, at the lines of its document; a document that is no
    /// resource gives none.
    #[test]
    fn test_multi_document_manifest_gives_one_entity_per_resource() {
        assert!(is_k8s_manifest(MULTI_DOCUMENT));
        assert!(is_k8s_manifest("apiVersion: v1\nkind: Service\n"));
        assert!(!is_k8s_manifest("a: 1\n---\nkind: only\n"));

        let entities = extract_entities_k8s(MULTI_DOCUMENT, "all.yaml", "repo");
        let found: Vec<(&str, &EntityKind, usize, usize)> = entities
            .iter()
            .map(|e| (e.fqn.as_str(), &e.kind, e.start_line, e.end_line))
            .collect();
        assert_eq!(
            found,
            [
                (
                    "k8s:shop/ConfigMap/web-config",
                    &EntityKind::K8sConfigMap,
                    2,
                    8
                ),
                (
                    "k8s:shop/Deployment/web",
                    &EntityKind::K8sDeployment,
                    13,
                    27
                ),
                ("k8s:default/Ingress/web", &EntityKind::K8sIngress, 29, 39),
            ]
        );
    }

    /// Issue #113: a resource names the ConfigMap, Secret or Service it
    /// uses by the FQN that resource has in its own namespace.
    #[test]
    fn test_resource_references_carry_the_target_fqn() {
        assert_eq!(
            references(MULTI_DOCUMENT, "k8s:shop/Deployment/web"),
            ["k8s:shop/ConfigMap/web-config", "k8s:shop/Secret/web-tls"]
        );
        assert_eq!(
            references(MULTI_DOCUMENT, "k8s:default/Ingress/web"),
            ["k8s:default/Service/web-svc"]
        );
    }

    /// Issue #314: a Pod holds the spec that a workload has in its template,
    /// and a CronJob in that of its jobs.
    #[test]
    fn test_pods_and_cron_jobs_are_read_like_deployments() {
        let pod = "{containers: [{name: app, image: app:v1}], \
                   volumes: [{configMap: {name: cfg}}, {secret: {secretName: sec}}]}";
        for (kind, spec) in [
            ("Deployment", "{template: {spec: POD}}"),
            ("CronJob", "{jobTemplate: {spec: {template: {spec: POD}}}}"),
            ("Pod", "POD"),
        ] {
            let source = "apiVersion: v1\nkind: KIND\nmetadata: {name: x}\nspec: SPEC\n"
                .replace("KIND", kind)
                .replace("SPEC", spec)
                .replace("POD", pod);
            assert_eq!(
                references(&source, &format!("k8s:default/{kind}/x")),
                [
                    "app:v1",
                    "k8s:default/ConfigMap/cfg",
                    "k8s:default/Secret/sec"
                ],
                "{kind}"
            );
            let entities = extract_entities_k8s(&source, "all.yaml", "repo");
            let summary = entities[0].docstring.as_deref();
            assert_eq!(summary, Some("container: app (app:v1)"), "{kind}");
        }
        // The `spec` of anything else is no pod.
        let other = "apiVersion: v1\nkind: Widget\nmetadata: {name: x}\nspec: POD\n";
        let other = other.replace("POD", pod);
        assert!(references(&other, "k8s:default/Widget/x").is_empty());
    }

    /// Issue #314: a `projected` volume mounts several resources, and writes
    /// the name of a Secret under `name`.
    #[test]
    fn test_projected_volume_names_each_of_its_sources() {
        let source = "\
apiVersion: apps/v1
kind: Deployment
metadata: {name: web}
spec:
  template:
    spec:
      volumes:
        - name: all
          projected:
            sources:
              - configMap: {name: cfg}
              - secret: {name: sec}
              - serviceAccountToken: {path: token}
";
        assert_eq!(
            references(source, "k8s:default/Deployment/web"),
            ["k8s:default/ConfigMap/cfg", "k8s:default/Secret/sec"]
        );
    }

    /// Issue #314: an Ingress may send what no rule takes to a Service, with
    /// or without rules.
    #[test]
    fn test_default_backend_of_an_ingress_is_referenced() {
        let ingress = "apiVersion: networking.k8s.io/v1\nkind: Ingress\nmetadata: {name: web}\n\
                       spec:\n  defaultBackend: {service: {name: fallback}}\n";
        let rules = "  rules: [{http: {paths: [{backend: {service: {name: api}}}]}}]\n";
        assert_eq!(
            references(ingress, "k8s:default/Ingress/web"),
            ["k8s:default/Service/fallback"]
        );
        assert_eq!(
            references(&format!("{ingress}{rules}"), "k8s:default/Ingress/web"),
            ["k8s:default/Service/fallback", "k8s:default/Service/api"]
        );
    }

    #[test]
    fn test_parse_deployment() {
        let source = r#"
apiVersion: apps/v1
kind: Deployment
metadata:
  name: nginx-deployment
  namespace: production
  labels:
    app: nginx
    tier: frontend
  annotations:
    description: Nginx web server
spec:
  replicas: 3
  selector:
    matchLabels:
      app: nginx
  template:
    spec:
      containers:
        - name: nginx
          image: nginx:1.21
"#;
        let entities = extract_entities_k8s(source, "/k8s/deploy.yml", "test-repo");
        let deploys: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::K8sDeployment)
            .collect();
        assert_eq!(deploys.len(), 1);
        assert_eq!(deploys[0].name, "Deployment nginx-deployment");
        assert!(deploys[0].fqn.contains("production/Deployment/nginx"));
        assert!(deploys[0].signature.as_ref().unwrap().contains("apps/v1"));
        assert!(deploys[0].signature.as_ref().unwrap().contains("app=nginx"));
        assert!(
            deploys[0]
                .docstring
                .as_ref()
                .unwrap()
                .contains("replicas: 3")
        );
        assert!(
            deploys[0]
                .docstring
                .as_ref()
                .unwrap()
                .contains("nginx:1.21")
        );
        assert!(!deploys[0].inline_comments.is_empty());
    }

    #[test]
    fn test_parse_service() {
        let source = r#"
apiVersion: v1
kind: Service
metadata:
  name: backend-svc
  namespace: default
spec:
  type: ClusterIP
  ports:
    - port: 8080
      name: http
    - port: 8443
      name: https
  selector:
    app: backend
"#;
        let entities = extract_entities_k8s(source, "/k8s/svc.yml", "test-repo");
        let svcs: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::K8sService)
            .collect();
        assert_eq!(svcs.len(), 1);
        assert_eq!(svcs[0].name, "Service backend-svc");
        assert!(svcs[0].docstring.as_ref().unwrap().contains("ClusterIP"));
        assert!(svcs[0].docstring.as_ref().unwrap().contains("8080"));
    }

    #[test]
    fn test_parse_configmap() {
        let source = r#"
apiVersion: v1
kind: ConfigMap
metadata:
  name: app-config
spec:
  data:
    APP_NAME: MyApp
"#;
        let entities = extract_entities_k8s(source, "/k8s/cm.yml", "test-repo");
        let cms: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::K8sConfigMap)
            .collect();
        assert_eq!(cms.len(), 1);
        assert_eq!(cms[0].name, "ConfigMap app-config");
    }

    #[test]
    fn test_parse_ingress() {
        let source = r#"
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: api-ingress
spec:
  rules:
    - host: api.example.com
      http:
        paths:
          - path: /
            backend:
              service:
                name: backend-svc
                port:
                  number: 8080
"#;
        let entities = extract_entities_k8s(source, "/k8s/ingress.yml", "test-repo");
        let ingrs: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::K8sIngress)
            .collect();
        assert_eq!(ingrs.len(), 1);
        assert_eq!(ingrs[0].name, "Ingress api-ingress");
        assert!(
            ingrs[0]
                .docstring
                .as_ref()
                .unwrap()
                .contains("api.example.com")
        );

        let refs = &ingrs[0].reference_intents;
        assert!(refs.iter().any(|r| {
            matches!(r, ReferenceIntent::ValueReference { value_name, .. } if value_name == "k8s:default/Service/backend-svc")
        }));
    }

    #[test]
    fn test_parse_multi_resource_yaml() {
        let source = r#"
apiVersion: apps/v1
kind: Deployment
metadata:
  name: dep1
spec:
  replicas: 1
  template:
    spec:
      containers:
        - name: app
          image: app:v1
---
apiVersion: v1
kind: Service
metadata:
  name: svc1
spec:
  ports:
    - port: 80
      name: http
---
apiVersion: v1
kind: ConfigMap
metadata:
  name: cm1
"#;
        let entities = extract_entities_k8s(source, "/k8s/multi.yml", "test-repo");
        let kinds: Vec<_> = entities.iter().map(|e| &e.kind).collect();
        assert_eq!(kinds.len(), 3);
        assert!(kinds.contains(&&EntityKind::K8sDeployment));
        assert!(kinds.contains(&&EntityKind::K8sService));
        assert!(kinds.contains(&&EntityKind::K8sConfigMap));
    }

    #[test]
    fn test_parse_unknown_kind() {
        let source = r#"
apiVersion: batch/v1
kind: CronJob
metadata:
  name: daily-backup
spec:
  schedule: "0 0 * * *"
"#;
        let entities = extract_entities_k8s(source, "/k8s/cron.yml", "test-repo");
        assert_eq!(entities.len(), 1);
        assert_eq!(entities[0].kind, EntityKind::K8sResource);
        assert_eq!(entities[0].name, "CronJob daily-backup");
    }

    #[test]
    fn test_parse_references_between_resources() {
        let source = r#"
apiVersion: apps/v1
kind: Deployment
metadata:
  name: app-dep
spec:
  selector:
    matchLabels:
      app: myapp
  template:
    spec:
      containers:
        - name: app
          image: myapp:v2
      volumes:
        - name: config
          configMap:
            name: app-config
        - name: secrets
          secret:
            secretName: app-creds
"#;
        let entities = extract_entities_k8s(source, "/k8s/refs.yml", "test-repo");
        assert_eq!(entities.len(), 1);
        let refs = &entities[0].reference_intents;
        assert!(refs.iter().any(|r| {
            matches!(r, ReferenceIntent::ValueReference { value_name, .. } if value_name == "k8s:default/ConfigMap/app-config")
        }));
        assert!(refs.iter().any(|r| {
            matches!(r, ReferenceIntent::ValueReference { value_name, .. } if value_name == "k8s:default/Secret/app-creds")
        }));
        assert!(refs.iter().any(|r| {
            matches!(r, ReferenceIntent::ValueReference { value_name, .. } if value_name == "myapp:v2")
        }));
        assert!(refs.iter().any(|r| {
            matches!(r, ReferenceIntent::ValueReference { value_name, .. } if value_name == "app=myapp")
        }));
    }

    #[test]
    fn test_parse_unnamed_port() {
        let source = r#"
apiVersion: v1
kind: Service
metadata:
  name: unnamed-svc
spec:
  ports:
    - port: 8080
"#;
        let entities = extract_entities_k8s(source, "/k8s/unnamed.yml", "test-repo");
        assert_eq!(entities.len(), 1);
        assert_eq!(entities[0].docstring, Some("port: 8080".to_string()));
    }
}
