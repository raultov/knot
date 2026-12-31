use crate::models::{EntityKind, ParsedEntity};
use crate::pipeline::parser::utils::truncate_string;

/// Parser for Java .properties files.
/// Supports: key=value, key: value, key value formats.
pub(crate) fn extract_entities_properties(
    source: &str,
    file_path: &str,
    repo_name: &str,
) -> Vec<ParsedEntity> {
    let mut entities = Vec::new();
    for property in written_properties(source) {
        // Shown on one line, those of the file a space apart.
        let lines: Vec<&str> = property.lines.iter().map(|line| line.trim_end()).collect();
        process_property_line(
            &lines.join(" "),
            &property.comments,
            file_path,
            repo_name,
            &mut entities,
        );
    }
    entities
}

/// The value a .properties file gives `key`: the last one it sets, `None` when
/// that is empty.
pub(crate) fn property(source: &str, key: &str) -> Option<String> {
    let properties = written_properties(source);
    let mut lines = properties
        .iter()
        .rev()
        .map(|property| property.lines.concat());
    let value = lines.find_map(|line| {
        let (name, value) = split_key_value(&line);
        (name == key).then(|| value.to_string())
    });
    value.filter(|value| !value.is_empty())
}

/// A property as its file writes it.
#[derive(Default)]
struct Written<'s> {
    /// The comments above it.
    comments: Vec<&'s str>,
    /// Its text on each of its lines, without the backslash that continues it
    /// on the next one.
    lines: Vec<&'s str>,
}

/// The properties of a file, read line by line as `java.util.Properties` does.
/// Comments: lines starting with # or ! are skipped.
/// Line continuation: an unescaped trailing \ joins with the next line.
fn written_properties(source: &str) -> Vec<Written<'_>> {
    let mut properties = Vec::new();
    let mut property = Written::default();
    for line in source.lines() {
        let line = line.trim_start();
        // A comment line is never continued (issue #170)
        if property.lines.is_empty() && line.starts_with(['#', '!']) {
            property.comments.push(line.trim_end());
            continue;
        }
        let is_continued = continues_on_next_line(line);
        let text = &line[..line.len() - usize::from(is_continued)];
        // A blank line starts no property.
        if !text.is_empty() || !property.lines.is_empty() {
            property.lines.push(text);
        }
        if !is_continued && !property.lines.is_empty() {
            properties.push(std::mem::take(&mut property));
        }
    }
    // The file ends on a line that continues.
    if !property.lines.is_empty() {
        properties.push(property);
    }
    properties
}

/// Whether `line` continues on the next one: as `java.util.Properties` reads
/// it, when it ends in an odd number of backslashes, the last one escaped by
/// none before it (`C:\\dir\\` ends the line, issue #170).
fn continues_on_next_line(line: &str) -> bool {
    line.chars().rev().take_while(|&ch| ch == '\\').count() % 2 == 1
}

fn process_property_line(
    line: &str,
    comments: &[&str],
    file_path: &str,
    repo_name: &str,
    entities: &mut Vec<ParsedEntity>,
) {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
        return;
    }

    let (key, value) = split_key_value(trimmed);

    let name = key.rsplit('.').next().unwrap_or(key);
    let fqn = format!("{}:{}:{}", repo_name, file_path, key);
    let signature = truncate_string(value, 200);

    let docstring = if !comments.is_empty() {
        Some(comments.join("\n"))
    } else {
        Some(format!("Config property: {}", key))
    };

    let embed_text = if value.is_empty() {
        key.to_string()
    } else {
        format!("{} = {}", key, value)
    };

    let mut entity = ParsedEntity::new(
        name,
        EntityKind::ConfigProperty,
        fqn,
        Some(signature),
        docstring,
        "properties",
        file_path,
        1,
        1,
        None,
        repo_name,
    );
    entity.embed_text = embed_text;
    entities.push(entity);
}

/// Splits a property line as `java.util.Properties` does: the key ends at
/// its first unescaped `=`, `:` or whitespace, whichever comes first, and
/// the separator is that whitespace followed by at most one `=` or `:`
/// (issue #167). A line without a separator is a key with no value.
fn split_key_value(line: &str) -> (&str, &str) {
    let mut escaped = false;
    let end = line.char_indices().find_map(|(pos, ch)| {
        if escaped {
            escaped = false;
            return None;
        }
        match ch {
            '\\' => {
                escaped = true;
                None
            }
            '=' | ':' => Some(pos),
            c if c.is_whitespace() => Some(pos),
            _ => None,
        }
    });
    let Some(end) = end else {
        return (line, "");
    };
    let rest = line[end..].trim_start();
    let rest = rest.strip_prefix(['=', ':']).map_or(rest, str::trim_start);
    (&line[..end], rest.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_simple_pairs() {
        let source = r#"
key1=value1
key2=value2
key3=value3
"#;
        let entities = extract_entities_properties(source, "app.properties", "test-repo");
        let props: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ConfigProperty)
            .collect();
        assert_eq!(props.len(), 3);
        assert!(props.iter().any(|p| p.name == "key1"));
        assert!(props.iter().any(|p| p.name == "key2"));
        assert!(props.iter().any(|p| p.name == "key3"));
    }

    #[test]
    fn test_parse_colon_delimiter() {
        let source = r#"
key1: value1
key2: value2
"#;
        let entities = extract_entities_properties(source, "app.properties", "test-repo");
        let props: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ConfigProperty)
            .collect();
        assert_eq!(props.len(), 2);
        let e1 = props.iter().find(|p| p.name == "key1").unwrap();
        assert_eq!(e1.signature.as_ref().unwrap(), "value1");
    }

    #[test]
    fn test_parse_comments() {
        let source = r#"
# This is a comment
! This is also a comment
key1=value1
# Another comment
key2=value2
"#;
        let entities = extract_entities_properties(source, "app.properties", "test-repo");
        let props: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ConfigProperty)
            .collect();
        assert_eq!(props.len(), 2);
    }

    #[test]
    fn test_parse_comment_as_docstring() {
        let source = r#"
# Database configuration
# Connection settings
spring.datasource.url=jdbc:mysql://localhost:3306/db
"#;
        let entities = extract_entities_properties(source, "app.properties", "test-repo");
        let props: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ConfigProperty)
            .collect();
        assert_eq!(props.len(), 1);
        let doc = props[0].docstring.as_ref().unwrap();
        assert!(doc.contains("Database configuration"));
        assert!(doc.contains("Connection settings"));
        assert_eq!(props[0].name, "url");
    }

    #[test]
    fn test_parse_multiline_values() {
        let source = r#"
spring.datasource.url=jdbc:mysql://localhost:3306/db \
    ?useSSL=false&serverTimezone=UTC
simple=value
"#;
        let entities = extract_entities_properties(source, "app.properties", "test-repo");
        let props: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::ConfigProperty)
            .collect();
        assert_eq!(props.len(), 2);
        let url_entity = props.iter().find(|p| p.name == "url").unwrap();
        assert!(
            url_entity
                .signature
                .as_ref()
                .unwrap()
                .contains("useSSL=false")
        );
        assert!(
            url_entity
                .signature
                .as_ref()
                .unwrap()
                .contains("serverTimezone=UTC")
        );
    }

    /// Issue #167: the key ends at its first separator, whichever it is.
    #[test]
    fn test_split_key_value_first_separator() {
        assert_eq!(
            split_key_value("spring.datasource.url: jdbc:mysql://db:3306/shop?useSSL=false"),
            (
                "spring.datasource.url",
                "jdbc:mysql://db:3306/shop?useSSL=false"
            )
        );
        assert_eq!(split_key_value("key = a=b"), ("key", "a=b"));
        assert_eq!(split_key_value("key\tvalue x"), ("key", "value x"));
        assert_eq!(split_key_value("key = = x"), ("key", "= x"));
        assert_eq!(split_key_value(r"a\:b=c"), (r"a\:b", "c"));
        assert_eq!(split_key_value("lonely"), ("lonely", ""));
    }

    /// Issue #170: a line continues only when it ends in an odd number of
    /// backslashes, and a comment line never does.
    #[test]
    fn test_escaped_trailing_backslash_ends_the_line() {
        let source =
            "win.path=C:\\\\dir\\\\\nafter.path=kept\n# note \\\nnext=1\nodd=a\\\\\\\n  b\n";
        let entities = extract_entities_properties(source, "app.properties", "test-repo");
        let props: Vec<_> = entities
            .iter()
            .map(|e| (e.fqn.as_str(), e.signature.as_deref().unwrap_or_default()))
            .collect();
        assert_eq!(
            props,
            [
                ("test-repo:app.properties:win.path", r"C:\\dir\\"),
                ("test-repo:app.properties:after.path", "kept"),
                ("test-repo:app.properties:next", "1"),
                ("test-repo:app.properties:odd", r"a\\ b"),
            ]
        );
    }

    /// Issue #310: a value is read as `java.util.Properties` reads it.
    #[test]
    fn test_value_of_a_property() {
        for (source, expected) in [
            ("group=org.qa", Some("org.qa")),
            ("  group : org.qa  \r\nversion=1", Some("org.qa")),
            ("group org.qa", Some("org.qa")),
            // Its lines are joined by nothing.
            ("group=org.\\\n    qa\nversion=1", Some("org.qa")),
            ("group=org.qa\\", Some("org.qa")),
            ("gr\\\n  oup=org.qa", Some("org.qa")),
            (
                "group=org.old\n# group=org.none\ngroup=org.qa",
                Some("org.qa"),
            ),
            ("# old \\\ngroup=org.qa", Some("org.qa")),
            ("group=org.old\ngroup=", None),
            ("group", None),
            ("GROUP=org.qa\nprojectGroup=org.qa\nmy.group=org.qa", None),
            ("name=a\\\ngroup=org.qa", None),
            ("", None),
        ] {
            assert_eq!(property(source, "group").as_deref(), expected, "{source}");
        }
    }

    #[test]
    fn test_parse_empty_file() {
        let source = "";
        let entities = extract_entities_properties(source, "empty.properties", "test-repo");
        assert!(entities.is_empty());
    }
}
