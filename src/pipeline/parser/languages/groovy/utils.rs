use crate::pipeline::parser::comments::strip_comment_markers;

/// What a line leaves open for the next ones.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum OpenSpan {
    #[default]
    Nothing,
    BlockComment,
    /// A string closed by these three quotes.
    TextBlock(&'static str),
}

/// The code of a source line, its comments left out, and the braces of that
/// code: those of a string or of a pattern are text (issue #228).
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct CodeLine {
    pub(super) text: String,
    pub(super) opened: usize,
    pub(super) closed: usize,
}

/// Where the string of which `text` follows the opening mark ends, past its
/// `closing` mark. None when it goes on to the next line.
fn end_of_string(text: &str, closing: &str) -> Option<usize> {
    let mut escaped = false;
    text.char_indices().find_map(|(i, c)| {
        if std::mem::take(&mut escaped) {
            return None;
        }
        escaped = c == '\\';
        text[i..].starts_with(closing).then(|| i + closing.len())
    })
}

/// Whether a `/` after `code` starts a pattern (`x =~ /\{.*/`) rather than
/// dividing: Groovy reads a division after a value only.
fn starts_pattern(code: &str) -> bool {
    let code = code.trim_end();
    let word = code
        .rsplit(|c: char| !c.is_alphanumeric() && c != '_')
        .next()
        .unwrap_or_default();
    let follows_value = if word.is_empty() {
        code.ends_with([')', ']', '}', '"', '\'', '/', '$'])
            || code.ends_with("++")
            || code.ends_with("--")
    } else {
        !matches!(word, "return" | "case" | "in" | "assert" | "else")
    };
    !follows_value
}

/// The length of the string literal `rest` starts with, after `code`. A text
/// block reaches the end of the line when nothing closes it there, and `open`
/// tells that it goes on; a lone quote is one of a text taken for code.
fn string_length(code: &str, rest: &str, open: &mut OpenSpan) -> Option<usize> {
    for quotes in ["\"\"\"", "'''"] {
        if let Some(text) = rest.strip_prefix(quotes) {
            let end = end_of_string(text, quotes);
            if end.is_none() {
                *open = OpenSpan::TextBlock(quotes);
            }
            return Some(end.map_or(rest.len(), |end| quotes.len() + end));
        }
    }
    for quote in ["\"", "'"] {
        if let Some(text) = rest.strip_prefix(quote) {
            return end_of_string(text, quote).map(|end| quote.len() + end);
        }
    }
    let pattern = rest.strip_prefix('/').filter(|_| starts_pattern(code))?;
    end_of_string(pattern, "/").map(|end| 1 + end)
}

/// Reads one source line, `open` being what the lines before it left open:
/// neither the rest of a comment nor that of a string is code, which keeps
/// the words of a Javadoc or of a text from being taken for declarations and
/// their braces for scopes.
pub(super) fn code_of_line(line: &str, open: &mut OpenSpan) -> CodeLine {
    let mut code = CodeLine::default();
    let mut rest = line.trim();
    loop {
        let closed = match *open {
            OpenSpan::Nothing => Some(0),
            OpenSpan::BlockComment => rest.find("*/").map(|end| end + 2),
            OpenSpan::TextBlock(quotes) => end_of_string(rest, quotes),
        };
        let Some(end) = closed else {
            break;
        };
        *open = OpenSpan::Nothing;
        rest = &rest[end..];

        if rest.starts_with("//") {
            break;
        }
        if let Some(comment) = rest.strip_prefix("/*") {
            *open = OpenSpan::BlockComment;
            rest = comment;
            continue;
        }
        let Some(next) = rest.chars().next() else {
            break;
        };
        let taken = string_length(&code.text, rest, open).unwrap_or_else(|| {
            code.opened += usize::from(next == '{');
            code.closed += usize::from(next == '}');
            next.len_utf8()
        });
        code.text.push_str(&rest[..taken]);
        rest = &rest[taken..];
    }
    code.text.truncate(code.text.trim_end().len());
    if code.text.starts_with(char::is_whitespace) {
        code.text = code.text.trim_start().to_string();
    }
    code
}
/// Extract package name from source (e.g., `package com.example.service`)
// Reserved for future package resolution
pub(super) fn extract_package(source: &str) -> Option<String> {
    for line in source.lines().take(20) {
        let trimmed = line.trim();
        if let Some(pkg) = trimmed.strip_prefix("package ") {
            let name = pkg.trim().trim_end_matches(';').trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    None
}
/// Build a fully-qualified name: package.parent.method or package.method
// Reserved for future FQN construction
pub(super) fn build_fqn(package: &Option<String>, parent: &Option<String>, name: &str) -> String {
    match (package, parent) {
        (Some(pkg), Some(enclosing_class)) => format!("{}.{}.{}", pkg, enclosing_class, name),
        (Some(pkg), None) => format!("{}.{}", pkg, name),
        (None, Some(enclosing_class)) => format!("{}.{}", enclosing_class, name),
        (None, None) => name.to_string(),
    }
}
/// Walks backwards from the line preceding `decl_line_idx` (0-based) collecting
/// the GroovyDoc / comment block that documents the declaration.
///
/// Policy (backwards walk from the declaration):
/// 1. Skip (without stopping the search): annotation lines (`@X`) and at most
///    one blank line — same tolerance as the generic tree-sitter extractor.
/// 2. Capture: an adjacent `/** ... */` / `/* ... */` block, or a burst of
///    consecutive `//` lines. Only the adjacent block is taken.
/// 3. Stop immediately (returning whatever was captured, or `None`) on any
///    other non-empty code line (`package`, `import`, statements) or at the
///    start of the file — this protects against license headers leaking into
///    the first class of a file.
/// 4. Markers (`/**`, `*/`, leading `*`, `//`) are stripped via
///    [`strip_comment_markers`]; an empty cleaned result maps to `None`.
pub(super) fn extract_preceding_docstring(lines: &[&str], decl_line_idx: usize) -> Option<String> {
    let non_empty = |cleaned: String| (!cleaned.trim().is_empty()).then_some(cleaned);

    // Phase 1: skip annotations and at most one blank line.
    let mut idx = decl_line_idx;
    let mut blank_seen = false;
    while idx > 0 {
        let prev = lines[idx - 1].trim();
        if prev.starts_with('@') {
            idx -= 1;
            continue;
        }
        if prev.is_empty() && !blank_seen {
            blank_seen = true;
            idx -= 1;
            continue;
        }
        break;
    }
    if idx == 0 {
        return None;
    }

    let last = lines[idx - 1].trim();

    // Case A: block comment — `/** ... */` or `/* ... */`.
    if last.ends_with("*/") {
        if last.starts_with("/*") {
            // Opener and closer on the same line (or this IS the opener line of
            // a block whose body sits above is impossible: the closer is here).
            return non_empty(strip_comment_markers(last));
        }
        if !last.starts_with('*') {
            // `code(); /* inline */` — trailing comment on a code line is not a
            // docstring.
            return None;
        }
        // Multi-line block: walk back through `*` continuation lines until the
        // `/*` opener.
        let mut block: Vec<&str> = vec![lines[idx - 1]];
        let mut j = idx - 1;
        while j > 0 {
            j -= 1;
            let t = lines[j].trim();
            if t.starts_with("/*") {
                block.push(lines[j]);
                block.reverse();
                return non_empty(strip_comment_markers(&block.join("\n")));
            }
            if t.starts_with('*') {
                block.push(lines[j]);
                continue;
            }
            // Non-comment line reached before the opener → malformed block.
            return None;
        }
        // Start of file reached without an opener → malformed block.
        return None;
    }

    // Case B: burst of consecutive `//` line comments.
    if last.starts_with("//") {
        let mut j = idx - 1;
        let mut burst: Vec<&str> = Vec::new();
        loop {
            if !lines[j].trim().starts_with("//") {
                break;
            }
            burst.push(lines[j]);
            if j == 0 {
                break;
            }
            j -= 1;
        }
        burst.reverse();
        return non_empty(strip_comment_markers(&burst.join("\n")));
    }

    None
}
/// Strips every balanced `<...>` section from `input`, preserving any characters
/// outside them. We use a manual depth counter instead of a regex so that nested
/// generics like `Map<List<X>, Y>` are erased in a single pass. This both
/// neutralizes generic bounds (`class Box<T extends Comparable>`) and discards
/// type arguments on the parent (`extends AbstractRepo<Order, Long>`).
pub(super) fn strip_balanced_generics(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut depth: i32 = 0;
    for ch in input.chars() {
        match ch {
            '<' => depth += 1,
            '>' if depth > 0 => depth -= 1,
            '>' => {} // unbalanced '>' — drop silently (defensive)
            _ if depth == 0 => out.push(ch),
            _ => {} // skip chars inside generics
        }
    }
    out
}
/// Validates a single parent/interface name token: must start with an
/// alphabetic character, may contain alphanumerics, underscores and dots.
pub(super) fn is_valid_type_name(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut chars = s.chars();
    let first = chars.next().unwrap();
    if !first.is_alphabetic() && first != '_' {
        return false;
    }
    chars.all(|c| c.is_alphanumeric() || c == '_' || c == '.')
}
/// Returns true when `s` is a Groovy/Java identifier.
pub(super) fn is_valid_identifier(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut chars = s.chars();
    let first = chars.next().unwrap();
    if !first.is_alphabetic() && first != '_' {
        return false;
    }
    chars.all(|c| c.is_alphanumeric() || c == '_')
}
