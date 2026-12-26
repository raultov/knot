use serde::Deserialize;
use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_yaml::{Mapping, Value};

use crate::models::{EntityKind, ParsedEntity};
use crate::pipeline::parser::key_path::KeyPath;
use crate::pipeline::parser::utils::truncate_string;

/// Maximum nesting depth for YAML tree walking to prevent pathological files.
const MAX_DEPTH: usize = 10;

pub(crate) fn extract_entities_yaml(
    source: &str,
    file_path: &str,
    repo_name: &str,
) -> Vec<ParsedEntity> {
    let mut entities = Vec::new();

    // Handle multi-document YAML (--- separated)
    for document in yaml_documents(source) {
        if let Ok(value) = parse_with_key_texts(document.text) {
            walk_yaml(
                &KeyPath::default(),
                &value,
                0,
                file_path,
                repo_name,
                &mut entities,
            );
        }
    }

    entities
}

/// A document of a `---`-separated YAML stream and the lines it spans.
pub(super) struct YamlDocument<'a> {
    pub(super) text: &'a str,
    pub(super) start_line: usize,
    pub(super) end_line: usize,
}

/// The non-empty documents of `source`, a YAML stream whose documents are
/// separated by `---` lines. Each is parsed alone, so an error in one hides
/// no other: the iterator of `serde_yaml` never ends once it met one.
pub(super) fn yaml_documents(source: &str) -> Vec<YamlDocument<'_>> {
    const SEPARATOR: &str = "---";
    let separators = source.match_indices(SEPARATOR).map(|(at, _)| at);
    let separators = separators.filter(|&at| {
        let after = source[at + SEPARATOR.len()..].chars().next();
        (at == 0 || source[..at].ends_with('\n')) && after.is_none_or(char::is_whitespace)
    });
    let mut documents = Vec::new();
    let mut start = 0;
    for end in separators.chain(std::iter::once(source.len())) {
        let raw = &source[start..end];
        let text = raw.trim();
        if !text.is_empty() {
            let leading = raw.len() - raw.trim_start().len();
            let start_line = 1 + source[..start + leading].matches('\n').count();
            documents.push(YamlDocument {
                text,
                start_line,
                end_line: start_line + text.matches('\n').count(),
            });
        }
        start = (end + SEPARATOR.len()).min(source.len());
    }
    documents
}

/// Every document of `source` that is YAML.
pub(crate) fn parse_yaml_documents(source: &str) -> impl Iterator<Item = Value> {
    yaml_documents(source)
        .into_iter()
        .filter_map(|document| parse_with_key_texts(document.text).ok())
}

/// The YAML document `source`, each key that is an integer, a float, a
/// boolean or null replaced by its text: `serde_yaml` reads `0x1F` as 31 and
/// `True` as true (issue #233).
///
/// Maven replaces the `@project.version@` of a resource before Spring reads
/// it, and no scalar may start with `@`: such a value is read as if it were
/// quoted.
pub(super) fn parse_with_key_texts(source: &str) -> serde_yaml::Result<Value> {
    read_with_key_texts(source).or_else(|error| {
        let quoted = quote_maven_tokens(source).ok_or(error)?;
        read_with_key_texts(&quoted)
    })
}

/// `source` with the values that start with `@` between quotes, `None`
/// without any.
fn quote_maven_tokens(source: &str) -> Option<String> {
    let mut found = false;
    let mut quoted = String::with_capacity(source.len());
    for line in source.split_inclusive('\n') {
        let value = [": @", "- @"]
            .iter()
            .filter_map(|start| line.find(start))
            .min()
            .map(|at| line.split_at(at + 2));
        let Some((before, value)) = value else {
            quoted.push_str(line);
            continue;
        };
        found = true;
        let end = value.find(" #").unwrap_or(value.len());
        let (value, after) = value.split_at(value[..end].trim_end().len());
        quoted.push_str(&format!("{before}'{}'{after}", value.replace('\'', "''")));
    }
    found.then_some(quoted)
}

fn read_with_key_texts(source: &str) -> serde_yaml::Result<Value> {
    let Ok(value) = serde_yaml::from_str(source) else {
        // Two keys of one value, `1.1` and `1.10`, are an error. Those of a
        // JSON value are strings: it is read with their texts.
        return serde_yaml::from_str::<serde_json::Value>(source).and_then(serde_yaml::to_value);
    };
    if !holds_typed_key(&value) {
        return Ok(value);
    }
    let texts = KeyTexts(&value).deserialize(serde_yaml::Deserializer::from_str(source));
    Ok(texts.unwrap_or(value))
}

/// Whether `serde_yaml` gives the value of `key`, a scalar, and not its text.
fn is_typed_key(key: &Value) -> bool {
    matches!(key, Value::Null | Value::Bool(_) | Value::Number(_))
}

fn holds_typed_key(value: &Value) -> bool {
    match value {
        Value::Mapping(map) => map
            .iter()
            .any(|(key, value)| is_typed_key(key) || holds_typed_key(value)),
        Value::Sequence(items) => items.iter().any(holds_typed_key),
        _ => false,
    }
}

/// Reads a second time what gave this value, now that the type of each key is
/// known: a scalar gives its text when it is asked for a string, and a
/// sequence or a mapping, which are keys too, an error.
struct KeyTexts<'a>(&'a Value);

impl<'de> DeserializeSeed<'de> for KeyTexts<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        if holds_typed_key(self.0) {
            deserializer.deserialize_any(self)
        } else {
            IgnoredAny::deserialize(deserializer).map(|_| self.0.clone())
        }
    }
}

impl<'de> Visitor<'de> for KeyTexts<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the sequence or mapping read before")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
        let mut texts = Vec::new();
        for item in self.0.as_sequence().into_iter().flatten() {
            texts.extend(items.next_element_seed(KeyTexts(item))?);
        }
        Ok(Value::Sequence(texts))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
        let mut texts = Mapping::new();
        for (key, value) in self.0.as_mapping().into_iter().flatten() {
            let text = if is_typed_key(key) {
                entries.next_key::<String>()?
            } else {
                entries.next_key::<IgnoredAny>()?;
                None
            };
            // A null key may have no text (`{: value}`).
            let text = text.filter(|text| !text.is_empty());
            texts.insert(
                text.map_or_else(|| key.clone(), Value::String),
                entries.next_value_seed(KeyTexts(value))?,
            );
        }
        Ok(Value::Mapping(texts))
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "function is verbose but correct — extraction deferred"
)]
fn walk_yaml(
    path: &KeyPath,
    value: &serde_yaml::Value,
    depth: usize,
    file_path: &str,
    repo_name: &str,
    entities: &mut Vec<ParsedEntity>,
) {
    if depth > MAX_DEPTH {
        return;
    }

    match value {
        serde_yaml::Value::Mapping(map) => {
            for (key, val) in map {
                let member = path.member(&key_to_string(key));
                walk_yaml(&member, val, depth + 1, file_path, repo_name, entities);
            }
        }
        serde_yaml::Value::Sequence(seq) => {
            for (i, item) in seq.iter().enumerate() {
                walk_yaml(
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
            let val_str = value_to_string(value);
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
                "yaml",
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

/// The text of a mapping key ([`parse_with_key_texts`]), so leaves under
/// `200:` and `404:` get distinct FQNs (issue #167); only a sequence, mapping
/// or tagged key becomes `?`.
pub(super) fn key_to_string(key: &serde_yaml::Value) -> String {
    match key {
        serde_yaml::Value::Sequence(_)
        | serde_yaml::Value::Mapping(_)
        | serde_yaml::Value::Tagged(_) => "?".to_string(),
        scalar => value_to_string(scalar),
    }
}

fn value_to_string(value: &serde_yaml::Value) -> String {
    match value {
        serde_yaml::Value::Null => "null".to_string(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        serde_yaml::Value::Number(n) => n.to_string(),
        serde_yaml::Value::String(s) => s.clone(),
        serde_yaml::Value::Sequence(_)
        | serde_yaml::Value::Mapping(_)
        | serde_yaml::Value::Tagged(_) => "[complex]".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_flat_keys() {
        let source = r#"
key1: value1
key2: 42
key3: true
"#;
        let entities = extract_entities_yaml(source, "/app/config.yml", "test-repo");
        let props: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ConfigProperty)
            .collect();
        assert_eq!(props.len(), 3);

        let names: Vec<&str> = props.iter().map(|p| p.name.as_str()).collect();
        assert!(names.contains(&"key1"));
        assert!(names.contains(&"key2"));
        assert!(names.contains(&"key3"));
    }

    /// Issue #243: a key holding a dot is the name of its value, whole.
    #[test]
    fn a_key_with_a_dot_is_a_name() {
        let source = "versions: { 1.10: x }\nlabels:\n  app.kubernetes.io/name: [web]\n";
        let entities = extract_entities_yaml(source, "config.yml", "qa");
        let named: Vec<(&str, &str)> = entities
            .iter()
            .map(|e| (e.name.as_str(), e.fqn.as_str()))
            .collect();
        assert_eq!(
            named,
            [
                ("1.10", "qa:config.yml:versions.1.10"),
                (
                    "app.kubernetes.io/name[0]",
                    "qa:config.yml:labels.app.kubernetes.io/name[0]"
                ),
            ]
        );
    }

    #[test]
    fn test_parse_nested_keys() {
        let source = r#"
spring:
  datasource:
    url: jdbc:mysql://localhost:3306/db
    username: admin
"#;
        let entities = extract_entities_yaml(source, "/app/application.yml", "test-repo");

        let props: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ConfigProperty)
            .collect();
        assert_eq!(props.len(), 2);

        let url_entity = props.iter().find(|p| p.name == "url").unwrap();
        assert!(url_entity.fqn.contains("spring.datasource.url"));

        let user_entity = props.iter().find(|p| p.name == "username").unwrap();
        assert_eq!(user_entity.signature.as_ref().unwrap(), "admin");
        assert!(user_entity.embed_text.contains("admin"));
    }

    #[test]
    fn test_parse_array_values() {
        let source = r#"
servers:
  - server1.example.com
  - server2.example.com
  - server3.example.com
"#;
        let entities = extract_entities_yaml(source, "/app/servers.yml", "test-repo");

        let props: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ConfigProperty)
            .collect();
        assert_eq!(props.len(), 3);
        assert!(props[0].fqn.contains("servers[0]"));
        assert!(props[1].fqn.contains("servers[1]"));
        assert!(props[2].fqn.contains("servers[2]"));
    }

    #[test]
    fn test_parse_depth_limit() {
        // Generate YAML nested 15 levels deep
        let mut yaml = String::new();
        for i in 0..15 {
            yaml.push_str(&format!("{}level{}:\n", "  ".repeat(i), i));
        }
        yaml.push_str(&"  ".repeat(15));
        yaml.push_str("leaf: too_deep\n");

        let entities = extract_entities_yaml(&yaml, "/app/deep.yml", "test-repo");

        let props: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ConfigProperty)
            .collect();
        // After depth 10, should stop walking deeper
        // Actually, depth 10 means we process at depth 10 and stop at 11+
        // The 10 levels + leaf = depth 11 which exceeds MAX_DEPTH (10)
        // So the leaf value at depth > 10 should NOT be extracted
        assert_eq!(
            props.len(),
            0,
            "Leaf beyond depth 10 should not be extracted"
        );
    }

    #[test]
    fn test_parse_multi_document_yaml() {
        let source = r#"
doc1_key: value1
---
doc2_key: value2
---
doc3_key: value3
"#;
        let entities = extract_entities_yaml(source, "/app/multi.yml", "test-repo");

        let props: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ConfigProperty)
            .collect();
        assert_eq!(props.len(), 3);
        assert!(props.iter().any(|p| p.fqn.contains("doc1_key")));
        assert!(props.iter().any(|p| p.fqn.contains("doc2_key")));
        assert!(props.iter().any(|p| p.fqn.contains("doc3_key")));
    }

    #[test]
    fn documents_are_separated_by_marker_lines_only() {
        let texts = |source: &str| -> Vec<(String, usize, usize)> {
            let documents = yaml_documents(source).into_iter();
            documents
                .map(|d| (d.text.to_string(), d.start_line, d.end_line))
                .collect()
        };
        let one = |text: &str, start, end| (text.to_string(), start, end);
        assert_eq!(
            texts("---\na: 1\n--- # second\r\nb: 2\nc: 3\n---"),
            [one("a: 1", 2, 2), one("# second\r\nb: 2\nc: 3", 3, 5)]
        );
        for whole in ["-----\na: 1", "a: b---\nc: --- d", "---a: 1\n----: 2"] {
            let lines = whole.lines().count();
            assert_eq!(texts(whole), [one(whole, 1, lines)], "{whole}");
        }
        assert!(texts("---\n---\n\n---").is_empty());
    }

    /// A document with an error hides neither those before nor after it, and
    /// a Maven token is no error.
    #[test]
    fn an_invalid_document_is_skipped_alone() {
        let source = "a: 1\n---\nb: [\n---\nversion: @project.version@\nlist:\n  - @a@/b c  # note\n  - it's\nurl: @it's@\n---\nc: 3\n";
        let keys: Vec<String> = extract_entities_yaml(source, "a.yaml", "repo")
            .into_iter()
            .map(|e| format!("{}={}", e.name, e.signature.unwrap_or_default()))
            .collect();
        assert_eq!(
            keys,
            [
                "a=1",
                "version=@project.version@",
                "list[0]=@a@/b c",
                "list[1]=it's",
                "url=@it's@",
                "c=3"
            ]
        );
    }

    /// Issues #167, #233: whatever a key is read as, its text is what the
    /// file holds.
    #[test]
    fn test_keys_keep_their_text() {
        let keys = |source: &str| -> Vec<String> {
            let entities = extract_entities_yaml(source, "a.yaml", "repo");
            let key = |e: ParsedEntity| e.fqn.replacen("repo:a.yaml:", "", 1);
            entities.into_iter().map(key).collect()
        };
        for text in [
            "200", "0x1F", "0o17", "0b11", "+7", "1_000", "007", "1.10", "1e3", ".inf", ".NaN",
            "true", "True", "FALSE", "null", "Null", "~", "yes", "name", "a b",
        ] {
            let nested = format!("top:\n  {text}:\n    leaf: 1\n  z: 2\n");
            assert_eq!(keys(&nested), [format!("top.{text}.leaf"), "top.z".into()]);
            // Quotes are not part of the text.
            let quoted = format!("'{text}': 1\n");
            assert_eq!(keys(&quoted), [text]);
        }

        // In any place of the document, a key reached through an alias or
        // beside one that has no text included.
        let source = "\
0x0A: &shared
  True: 1
list:
  - 0x0B: 1
  - [{0x0C: 1}]
again: *shared
? [a, 0x0D]
: 0x0E: 1
!tag 0x0F: 1
!!int 0x10: !tag {0x11: 1}
?
: 1
";
        assert_eq!(
            keys(source),
            [
                "0x0A.True",
                "list[0].0x0B",
                "list[1][0].0x0C",
                "again.True",
                "?.0x0E",
                "?",
                "0x10",
                "null",
            ]
        );
    }

    /// Keys of one value and different texts are several keys, and neither
    /// they nor a key written twice hide the others of the document.
    #[test]
    fn test_keys_of_one_value_are_kept_apart() {
        let source = "versions:\n  1.1: old\n  1.10: new\nname: app\nport: 1\nport: 2\n";
        let entities = extract_entities_yaml(source, "a.yaml", "repo");
        let mut read: Vec<_> = entities.iter().map(|e| e.embed_text.as_str()).collect();
        read.sort_unstable();
        assert_eq!(
            read,
            [
                "name = app",
                "port = 2",
                "versions.1.1 = old",
                "versions.1.10 = new"
            ]
        );
    }

    /// Only the text of the keys: a value is what YAML reads.
    #[test]
    fn test_values_beside_typed_keys_are_kept() {
        let entities = extract_entities_yaml("0x1F: 0x20\nTrue: [yes, ~]\n", "a.yaml", "repo");
        let read: Vec<_> = entities.iter().map(|e| e.embed_text.as_str()).collect();
        assert_eq!(read, ["0x1F = 32", "True[0] = yes", "True[1] = null"]);
    }

    #[test]
    fn test_empty_yaml() {
        let source = "";
        let entities = extract_entities_yaml(source, "/app/empty.yml", "test-repo");
        assert!(entities.is_empty());
    }
}
