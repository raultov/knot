//! Identifier tokenization shared by the indexing pipeline and the search
//! ranker.
//!
//! Both sides must slice identifiers the same way: the pipeline embeds the
//! token form (`useChangePassword` → `use change password`) in the embed
//! text and the Qdrant payload, and the search ranker splits query-side
//! identifiers with the same boundaries so lexical boosts agree on what a
//! "token" is.

use crate::models::LanguageFamily;

/// Split an identifier into lowercase tokens at snake_case, kebab-case and
/// camelCase boundaries.
///
/// `link_cross_repo_dependencies` → `link, cross, repo, dependencies`;
/// `similaritySearch` → `similarity, search`; `useChangePassword` →
/// `use, change, password`.
pub fn identifier_tokens(name: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for part in name.split(['_', '-', ' ', '.', ':', '/']) {
        let chars: Vec<char> = part.chars().collect();
        let mut current = String::new();
        for (i, &c) in chars.iter().enumerate() {
            let boundary = i > 0
                && (c.is_uppercase() && !chars[i - 1].is_uppercase()
                    || c.is_uppercase()
                        && chars[i - 1].is_uppercase()
                        && chars.get(i + 1).is_some_and(|next| next.is_lowercase()));
            if boundary {
                tokens.push(current.to_lowercase());
                current.clear();
            }
            current.push(c);
        }
        if !current.is_empty() {
            tokens.push(current.to_lowercase());
        }
    }
    tokens
}

/// Space-joined token form of an identifier (`useChangePassword` →
/// "use change password"). Single-token identifiers round-trip unchanged
/// apart from casing.
pub fn identifier_token_phrase(name: &str) -> String {
    identifier_tokens(name).join(" ")
}

/// The word for what `name`, declared in the file at `file_path`, is by the
/// conventions of its language: `useChangePassword` is a hook of React, which
/// its name never says.
fn conventional_word(name: &str, file_path: &str) -> Option<&'static str> {
    let is_hook = LanguageFamily::of_file(file_path) == Some(LanguageFamily::JavaScript)
        && name
            .strip_prefix("use")
            .is_some_and(|named| named.starts_with(|first: char| first.is_uppercase()));
    is_hook.then_some("hook")
}

/// The words an entity is known by: the tokens of its `name`, and what the
/// conventions of its language make of it.
pub fn entity_tokens(name: &str, file_path: &str) -> Vec<String> {
    let mut tokens = identifier_tokens(name);
    tokens.extend(conventional_word(name, file_path).map(str::to_string));
    tokens
}

/// Space-joined [`entity_tokens`]: `use change password hook`.
pub fn entity_token_phrase(name: &str, file_path: &str) -> String {
    entity_tokens(name, file_path).join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hook_is_known_as_one() {
        for (name, file, phrase) in [
            (
                "useChangePassword",
                "src/profile.tsx",
                "use change password hook",
            ),
            ("useId", "a.js", "use id hook"),
            ("user", "a.ts", "user"),
            ("useful", "a.ts", "useful"),
            ("use", "a.ts", "use"),
            ("UseFormProps", "a.ts", "use form props"),
            ("useCache", "Settings.java", "use cache"),
        ] {
            assert_eq!(entity_token_phrase(name, file), phrase, "{name} of {file}");
        }
    }

    #[test]
    fn tokenizes_camel_case() {
        assert_eq!(
            identifier_tokens("useChangePassword"),
            vec!["use", "change", "password"]
        );
        assert_eq!(
            identifier_token_phrase("similaritySearch"),
            "similarity search"
        );
    }

    #[test]
    fn tokenizes_snake_case() {
        assert_eq!(
            identifier_tokens("verify_credentials_or_fail"),
            vec!["verify", "credentials", "or", "fail"]
        );
    }

    #[test]
    fn tokenizes_qualified_names() {
        // Dots and path separators act as boundaries too, so FQN/path
        // fragments tokenize into their components.
        assert_eq!(
            identifier_tokens("auth::credentials::verify_password"),
            vec!["auth", "credentials", "verify", "password"]
        );
        assert_eq!(
            identifier_tokens("src/api/auth.rs"),
            vec!["src", "api", "auth", "rs"]
        );
    }

    #[test]
    fn single_token_roundtrips() {
        assert_eq!(identifier_token_phrase("login"), "login");
        assert!(identifier_token_phrase("").is_empty());
    }

    #[test]
    fn upper_acronyms_stay_one_token() {
        // Trailing-uppercase handling keeps an opening caps run together
        // while splitting on the lowercase transition (`HTTPServer` →
        // http, server).
        assert_eq!(identifier_tokens("HTTPServer"), vec!["http", "server"]);
        assert_eq!(identifier_tokens("ALL_CAPS"), vec!["all", "caps"]);
    }
}
