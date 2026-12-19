use crate::models::{EntityKind, ParsedEntity};
use crate::pipeline::parser::utils::truncate_string;

/// Line-by-line parser for Java .properties files.
/// Supports: key=value, key: value, key value formats.
/// Comments: lines starting with # or ! are skipped.
/// Line continuation: an unescaped trailing \ joins with the next line.
pub(crate) fn extract_entities_properties(
    source: &str,
    file_path: &str,
    repo_name: &str,
) -> Vec<ParsedEntity> {
    let mut entities = Vec::new();
    let mut pending_comments: Vec<String> = Vec::new();
    let mut current_line = String::new();

    for raw_line in source.lines() {
        let trimmed = raw_line.trim();

        // A comment line is never continued (issue #170)
        if current_line.is_empty() && (trimmed.starts_with('#') || trimmed.starts_with('!')) {
            pending_comments.push(trimmed.to_string());
            continue;
        }

        // Handle line continuation
        if continues_on_next_line(raw_line)
            && let Some(stripped) = trimmed.strip_suffix('\\')
        {
            let continuation = stripped.trim_end();
            if !current_line.is_empty() {
                current_line.push(' ');
            }
            current_line.push_str(continuation);
            continue;
        }

        // Complete the current property (may have been built from continuations)
        if !current_line.is_empty() {
            if !trimmed.is_empty() {
                current_line.push(' ');
                current_line.push_str(trimmed);
            }
            process_property_line(
                &current_line,
                &pending_comments,
                file_path,
                repo_name,
                &mut entities,
            );
            current_line.clear();
            pending_comments.clear();
            continue;
        }

        // Skip empty lines
        if trimmed.is_empty() {
            continue;
        }

        // Property line
        process_property_line(
            trimmed,
            &pending_comments,
            file_path,
            repo_name,
            &mut entities,
        );
        pending_comments.clear();
    }

    // Handle any trailing property (no newline at EOF)
    if !current_line.is_empty() {
        process_property_line(
            &current_line,
            &pending_comments,
            file_path,
            repo_name,
            &mut entities,
        );
    }

    entities
}

/// Whether `line` continues on the next one: as `java.util.Properties` reads
/// it, when it ends in an odd number of backslashes, the last one escaped by
/// none before it (`C:\\dir\\` ends the line, issue #170).
fn continues_on_next_line(line: &str) -> bool {
    line.chars().rev().take_while(|&ch| ch == '\\').count() % 2 == 1
}

fn process_property_line(
    line: &str,
    comments: &[String],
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

    #[test]
    fn test_parse_empty_file() {
        let source = "";
        let entities = extract_entities_properties(source, "empty.properties", "test-repo");
        assert!(entities.is_empty());
    }
}
