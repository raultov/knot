use super::lexer::Token;

/// Fastly VCL detection guard.
///
/// Returns `true` if the source of `tokens` contains any Fastly-exclusive
/// marker, meaning the parser must return an empty `Vec` (see spec §1.3).
/// Each one starts a statement: the word `error` of a comment, of a string or
/// of Varnish's `return (error)` is none.
pub(crate) fn is_fastly_vcl(tokens: &[Token]) -> bool {
    fn word(token: &Token) -> &str {
        match token {
            Token::Ident(name) => name,
            _ => "",
        }
    }
    let is_code = |token: &&Token| !matches!(token, Token::Comment(_));
    let code = std::iter::once(&Token::Punct(';')).chain(tokens.iter().filter(is_code));
    let code: Vec<&Token> = code.collect();
    code.windows(3).any(|near| {
        let starts = matches!(near[0], Token::Punct('{' | '}' | ';'));
        starts
            && match (word(near[1]), word(near[2])) {
                ("declare", "local") | ("sub", "vcl_fetch" | "vcl_log") | ("error", _) => true,
                ("table", name) => !name.is_empty(),
                _ => false,
            }
    })
}

#[cfg(test)]
mod tests {
    use super::super::lexer::tokenize;

    fn is_fastly_vcl(source: &str) -> bool {
        super::is_fastly_vcl(&tokenize(source).0)
    }

    #[test]
    fn test_is_fastly_declare_local_var() {
        assert!(is_fastly_vcl(
            r#"vcl 4.0;
declare local var.x STRING;
sub vcl_recv { }"#
        ));
    }

    #[test]
    fn test_is_fastly_table_definition() {
        assert!(is_fastly_vcl(
            r#"vcl 4.0;
table my_table {
    "key": "value",
}"#
        ));
    }

    #[test]
    fn test_is_fastly_sub_vcl_fetch() {
        assert!(is_fastly_vcl(
            r#"vcl 4.0;
sub vcl_fetch {
    set beresp.ttl = 60s;
}"#
        ));
    }

    #[test]
    fn test_is_fastly_sub_vcl_log() {
        assert!(is_fastly_vcl(
            r#"vcl 4.0;
sub vcl_log {
    std.log("test");
}"#
        ));
    }

    #[test]
    fn test_is_fastly_error_statement() {
        assert!(is_fastly_vcl(
            r#"vcl 4.0;
sub vcl_recv {
    error 750 "msg";
}"#
        ));
    }

    #[test]
    fn test_valid_varnish_is_not_fastly() {
        assert!(!is_fastly_vcl(
            r#"vcl 4.1;
import std;
backend default { .host = "127.0.0.1"; }
sub vcl_recv { return (hash); }"#
        ));
    }

    /// What comments and strings say left the whole file out of the index.
    #[test]
    fn test_words_of_varnish_are_no_markers() {
        for source in [
            "# return an error 404\nsub vcl_recv { }",
            "sub vcl_recv { /* ; */ // error 750\n}",
            "sub vcl_recv { return (synth(503, \"an error occurred\")); }",
            "sub vcl_backend_fetch { return (error); }",
            "sub vcl_backend_error { }\nbackend table none;",
        ] {
            assert!(!is_fastly_vcl(source), "{source}");
        }
        for source in [
            "sub vcl_recv { if (x) { error; } }",
            "sub vcl_recv { set x = 1; # why\n error 801 \"msg\"; }",
            "table names STRING { }",
        ] {
            assert!(is_fastly_vcl(source), "{source}");
        }
    }

    #[test]
    fn test_empty_source_is_not_fastly() {
        assert!(!is_fastly_vcl(""));
    }
}
