use crate::models::{EntityKind, ParsedEntity, VMOD_RECEIVER};

/// State threaded through the VCC directive handlers.
struct VccState<'a> {
    file_path: &'a str,
    repo_name: &'a str,
    current_module: Option<String>,
    current_object: Option<String>,
    current_object_fqn: Option<String>,
    /// Index in `entities` of the current `$Module`, which `$Event` extends.
    module_index: Option<usize>,
    /// Index in `entities` of the last `$Function`, `$Object` or `$Method`,
    /// which a following `$Restrict` extends.
    callable_index: Option<usize>,
    pending_prose: Vec<String>,
    entities: Vec<ParsedEntity>,
}

impl<'a> VccState<'a> {
    /// Handles the directive or prose line starting at 1-based `start_line`
    /// and ending at `end_line` (a directive may span several lines).
    fn process_line(&mut self, raw_line: &str, start_line: usize, end_line: usize) {
        let line = raw_line.trim();

        // Skip RST prose (non-$ lines)
        if !line.starts_with('$') {
            if !line.is_empty() && self.current_module.is_some() {
                self.pending_prose.push(raw_line.to_string());
            }
            return;
        }

        let directive = line.to_string();
        let prose = self.take_prose();

        if directive.starts_with("$Module ") {
            self.handle_module(&directive, start_line, prose);
        } else if directive.starts_with("$Function ") {
            self.handle_function(&directive, start_line, end_line, prose);
        } else if directive.starts_with("$Object ") {
            self.handle_object(&directive, start_line, end_line, prose);
        } else if directive.starts_with("$Method ") {
            self.handle_method(&directive, start_line, end_line, prose);
        } else if directive.starts_with("$Event") {
            self.handle_event(&directive);
        } else if directive.starts_with("$Restrict") {
            self.append_directive(self.callable_index, &directive);
        } else {
            self.handle_other(&directive);
        }
    }

    /// `$Event <handler>` names the module's event function: it is recorded
    /// in the signature of the current `$Module` (issue #165).
    fn handle_event(&mut self, directive: &str) {
        self.append_directive(self.module_index, directive);
        self.handle_other(directive);
    }

    /// Appends `directive` to the signature of the entity at `index`, so
    /// `$Event` and `$Restrict` stay searchable on the entity they qualify.
    fn append_directive(&mut self, index: Option<usize>, directive: &str) {
        let Some(entity) = index.and_then(|i| self.entities.get_mut(i)) else {
            return;
        };
        let directive = directive.split_whitespace().collect::<Vec<_>>().join(" ");
        entity.signature = Some(match entity.signature.take() {
            Some(sig) => format!("{sig} {directive}"),
            None => directive,
        });
    }

    /// Joins the prose accumulated since the last directive (if any).
    fn take_prose(&mut self) -> Option<String> {
        if self.pending_prose.is_empty() {
            return None;
        }
        let doc = self.pending_prose.join("\n");
        self.pending_prose.clear();
        if doc.trim().is_empty() {
            None
        } else {
            Some(doc)
        }
    }

    fn handle_module(&mut self, directive: &str, start_line: usize, prose: Option<String>) {
        self.current_object = None;
        self.current_object_fqn = None;
        let (name, section, desc) = parse_module_directive(directive);
        let module_name = name.clone();
        self.current_module = Some(module_name.clone());

        let entity = ParsedEntity::new(
            module_name.clone(),
            EntityKind::VccModule,
            format!("{VMOD_RECEIVER}{module_name}"),
            Some(format!(
                "$Module {} {} {}",
                name,
                section.unwrap_or_default(),
                desc.unwrap_or_default()
            )),
            prose,
            "vcc",
            self.file_path,
            start_line,
            start_line,
            None,
            self.repo_name,
        );
        self.module_index = Some(self.entities.len());
        self.callable_index = None;
        self.entities.push(entity);
    }

    /// Pushes a `$Function`, `$Object` or `$Method` entity, which a
    /// following `$Restrict` qualifies.
    fn push_callable(&mut self, entity: ParsedEntity) {
        self.callable_index = Some(self.entities.len());
        self.entities.push(entity);
    }

    fn handle_function(
        &mut self,
        directive: &str,
        start_line: usize,
        end_line: usize,
        prose: Option<String>,
    ) {
        let Some(module) = self.current_module.clone() else {
            return;
        };
        let (ret_type, func_name, params) = parse_function_directive(directive);
        // Exclude PRIV_* params from the signature
        let vcl_params = vcl_visible_params(&params);

        let sig = if vcl_params.is_empty() {
            format!("$Function {} {}()", ret_type, func_name)
        } else {
            format!(
                "$Function {} {}({})",
                ret_type,
                func_name,
                vcl_params.join(", ")
            )
        };

        let entity = ParsedEntity::new(
            func_name.clone(),
            EntityKind::VccFunction,
            format!("{VMOD_RECEIVER}{module}::{func_name}"),
            Some(sig),
            prose,
            "vcc",
            self.file_path,
            start_line,
            end_line,
            None,
            self.repo_name,
        );
        self.push_callable(entity);
        self.current_object = None;
        self.current_object_fqn = None;
    }

    fn handle_object(
        &mut self,
        directive: &str,
        start_line: usize,
        end_line: usize,
        prose: Option<String>,
    ) {
        let Some(module) = self.current_module.clone() else {
            return;
        };
        let (obj_name, ctor_params) = parse_object_directive(directive);
        let sig = if ctor_params.is_empty() {
            format!("$Object {}()", obj_name)
        } else {
            format!("$Object {}({})", obj_name, ctor_params.join(", "))
        };

        let fqn = format!("{VMOD_RECEIVER}{module}::{obj_name}");
        self.current_object = Some(obj_name.clone());
        self.current_object_fqn = Some(fqn.clone());

        let entity = ParsedEntity::new(
            obj_name,
            EntityKind::VccObject,
            fqn,
            Some(sig),
            prose,
            "vcc",
            self.file_path,
            start_line,
            end_line,
            None,
            self.repo_name,
        );
        self.push_callable(entity);
    }

    fn handle_method(
        &mut self,
        directive: &str,
        start_line: usize,
        end_line: usize,
        prose: Option<String>,
    ) {
        // gotcha 14: positional binding to preceding $Object
        let (Some(_obj_name), Some(_module), Some(obj_fqn)) = (
            &self.current_object,
            &self.current_module,
            &self.current_object_fqn,
        ) else {
            // $Method before any $Object is malformed — skip
            return;
        };

        let (ret_type, method_name, params) = parse_function_directive(directive);
        // Strip leading '.' from method name
        let clean_name = method_name.strip_prefix('.').unwrap_or(&method_name);

        let vcl_params = vcl_visible_params(&params);

        let sig = if vcl_params.is_empty() {
            format!("$Method {} .{}()", ret_type, clean_name)
        } else {
            format!(
                "$Method {} .{}({})",
                ret_type,
                clean_name,
                vcl_params.join(", ")
            )
        };

        let fqn = format!("{}::{}", obj_fqn, clean_name);

        let entity = ParsedEntity::new(
            clean_name.to_string(),
            EntityKind::VccMethod,
            fqn,
            Some(sig),
            prose,
            "vcc",
            self.file_path,
            start_line,
            end_line,
            None,
            self.repo_name,
        );
        self.push_callable(entity);
    }

    /// `$ABI`, `$Alias`, `$Synopsis`, `$Prefix` and `$Event` are not
    /// entities, and end the current `$Object`. `$Restrict` is handled apart:
    /// it qualifies the preceding callable and keeps the object open.
    fn handle_other(&mut self, _directive: &str) {
        self.current_object = None;
        self.current_object_fqn = None;
        self.callable_index = None;
    }
}

/// Splits `source` into its logical lines with their 1-based start and end
/// line numbers: a `$Function`, `$Object` or `$Method` whose parameter list
/// is left open continues on the following lines until it closes
/// (issue #166), its lines joined by a space.
fn logical_lines(source: &str) -> Vec<(String, usize, usize)> {
    let mut lines = source.lines().enumerate();
    let mut logical = Vec::new();
    while let Some((index, raw_line)) = lines.next() {
        let mut text = raw_line.to_string();
        let mut end = index;
        let head = raw_line.trim_start();
        if ["$Function ", "$Object ", "$Method "]
            .iter()
            .any(|d| head.starts_with(d))
        {
            let mut depth = paren_depth(raw_line);
            while depth > 0 {
                let Some((next_index, next_line)) = lines.next() else {
                    break;
                };
                text.push(' ');
                text.push_str(next_line.trim());
                end = next_index;
                depth += paren_depth(next_line);
            }
        }
        logical.push((text, index + 1, end + 1));
    }
    logical
}

/// Opening minus closing parentheses of `line`, those inside a double-quoted
/// string aside (`STRING open = "("`, issue #171).
fn paren_depth(line: &str) -> i64 {
    let mut depth = 0;
    let mut in_string = false;
    let mut escaped = false;
    for ch in line.chars() {
        if in_string {
            match ch {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
    }
    depth
}

pub(crate) fn extract_entities_vcc(
    source: &str,
    file_path: &str,
    repo_name: &str,
) -> Vec<ParsedEntity> {
    let mut state = VccState {
        file_path,
        repo_name,
        current_module: None,
        current_object: None,
        current_object_fqn: None,
        module_index: None,
        callable_index: None,
        pending_prose: Vec::new(),
        entities: Vec::new(),
    };

    for (line, start_line, end_line) in logical_lines(source) {
        state.process_line(&line, start_line, end_line);
    }

    state.entities
}
fn parse_module_directive(line: &str) -> (String, Option<String>, Option<String>) {
    // $Module <name> <section> "<desc>"
    let rest = line.strip_prefix("$Module ").unwrap_or(line);
    let parts = split_quoted(rest);
    let name = parts.first().map(|s| s.to_string()).unwrap_or_default();
    let section = parts.get(1).map(|s| s.to_string());
    let desc = parts.get(2).map(|s| s.to_string());
    (name, section, desc)
}

fn parse_function_directive(line: &str) -> (String, String, Vec<String>) {
    // $Function <rettype> <name>(<params>)
    let rest = line
        .strip_prefix("$Function ")
        .or_else(|| line.strip_prefix("$Method "))
        .unwrap_or(line);
    let rest = rest.trim();

    // Find ret_type (first word)
    let (ret_type, rest) = rest.split_once(' ').unwrap_or((rest, ""));
    let rest = rest.trim();

    let (name, params) = split_name_and_params(rest);
    (ret_type.to_string(), name, params)
}

/// Split `<name>(<params>)` into its name and comma-separated, trimmed
/// parameter list. Returns `(rest, [])` when no parenthesized list is present.
fn split_name_and_params(rest: &str) -> (String, Vec<String>) {
    if let Some(paren) = rest.find('(') {
        let name = rest[..paren].trim().to_string();
        let params_str = rest[paren + 1..].trim();
        let params_str = params_str.strip_suffix(')').unwrap_or(params_str);
        (name, split_params(params_str))
    } else {
        (rest.to_string(), Vec::new())
    }
}

/// Split a comma-separated parameter list body into trimmed params.
fn split_params(params_str: &str) -> Vec<String> {
    if params_str.is_empty() {
        Vec::new()
    } else {
        params_str
            .split(',')
            .map(|p| p.trim().to_string())
            .collect()
    }
}

/// Filter out Varnish `PRIV_*` (privileged) params — they are runtime-injected
/// by the VMOD machinery and must not appear in the VCL-facing signature.
fn vcl_visible_params(params: &[String]) -> Vec<String> {
    params
        .iter()
        .filter(|p| !p.starts_with("PRIV_") && !p.starts_with("priv_") && !p.contains("PRIV_"))
        .cloned()
        .collect()
}

fn parse_object_directive(line: &str) -> (String, Vec<String>) {
    // $Object <name>(<ctor-params>)
    let rest = line.strip_prefix("$Object ").unwrap_or(line);
    let rest = rest.trim();

    split_name_and_params(rest)
}

/// Split on spaces but respect double-quoted arguments.
fn split_quoted(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in s.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            current.push(ch);
        } else if ch == ' ' && !in_quotes {
            if !current.is_empty() {
                parts.push(current.clone());
                current.clear();
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_vcc_module() {
        let src = r#"$Module cookie 3 "Varnish Cookie Module"
"#;
        let entities = extract_entities_vcc(src, "vmod_cookie.vcc", "test-repo");
        let modules: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::VccModule)
            .collect();
        assert_eq!(modules.len(), 1);
        assert_eq!(modules[0].name, "cookie");
        assert_eq!(modules[0].fqn, "vcc:cookie");
    }

    #[test]
    fn test_extract_vcc_function() {
        let src = r#"$Module cookie 3 ""
$Function VOID parse(STRING cookieheader)
"#;
        let entities = extract_entities_vcc(src, "vmod_cookie.vcc", "test-repo");
        let funcs: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::VccFunction)
            .collect();
        assert_eq!(funcs.len(), 1);
        assert_eq!(funcs[0].name, "parse");
        assert_eq!(funcs[0].fqn, "vcc:cookie::parse");
    }

    #[test]
    fn test_extract_vcc_function_with_rst_prose() {
        let src = r#"$Module cookie 3 ""

DESCRIPTION
===========

This VMOD parses cookies.

$Function VOID parse(STRING cookieheader)

Description of the parse function.

$Function STRING get(STRING cookiename)
"#;
        let entities = extract_entities_vcc(src, "vmod_cookie.vcc", "test-repo");
        let funcs: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::VccFunction)
            .collect();
        assert_eq!(funcs.len(), 2);
        // First function has docstring
        let parse_fn = &funcs[0];
        assert!(parse_fn.docstring.is_some());
        assert!(
            parse_fn
                .docstring
                .as_ref()
                .unwrap()
                .contains("VMOD parses cookies")
        );
    }

    #[test]
    fn test_extract_vcc_object_and_method() {
        let src = r#"$Module cookie 3 ""
$Object counter(STRING name, INT initial = 0)
$Method VOID .incr(INT n = 1)
$Method INT .get()
"#;
        let entities = extract_entities_vcc(src, "vmod_cookie.vcc", "test-repo");
        let objects: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::VccObject)
            .collect();
        assert_eq!(objects.len(), 1);
        assert_eq!(objects[0].name, "counter");
        assert_eq!(objects[0].fqn, "vcc:cookie::counter");

        let methods: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::VccMethod)
            .collect();
        assert_eq!(methods.len(), 2);
        assert_eq!(methods[0].name, "incr");
        assert_eq!(methods[0].fqn, "vcc:cookie::counter::incr");
        assert_eq!(methods[1].name, "get");
        assert_eq!(methods[1].fqn, "vcc:cookie::counter::get");
    }

    #[test]
    fn test_extract_vcc_priv_params_excluded() {
        let src = r#"$Module test 1 ""
$Function VOID proc(STRING s, PRIV_TASK, INT n)
"#;
        let entities = extract_entities_vcc(src, "test.vcc", "test-repo");
        let funcs: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::VccFunction)
            .collect();
        assert_eq!(funcs.len(), 1);
        let sig = funcs[0].signature.as_ref().unwrap();
        // PRIV_TASK should NOT appear in the signature
        assert!(!sig.contains("PRIV_TASK"));
        assert!(sig.contains("STRING s"));
        assert!(sig.contains("INT n"));
    }

    #[test]
    fn test_extract_vcc_enum_params() {
        let src = r#"$Module test 1 ""
$Function STRING pick(ENUM {one, two, three} e)
"#;
        let entities = extract_entities_vcc(src, "test.vcc", "test-repo");
        let funcs: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::VccFunction)
            .collect();
        assert_eq!(funcs.len(), 1);
        let sig = funcs[0].signature.as_ref().unwrap();
        assert!(sig.contains("ENUM"));
    }

    #[test]
    fn test_extract_vcc_abi_directive_skipped() {
        let src = r#"$Module cookie 3 ""
$ABI strict
$Function VOID parse(STRING s)
"#;
        let entities = extract_entities_vcc(src, "test.vcc", "test-repo");
        // $ABI should not produce an entity
        let funcs: Vec<_> = entities
            .iter()
            .filter(|e| e.kind == EntityKind::VccFunction)
            .collect();
        assert_eq!(funcs.len(), 1);
    }

    /// Issue #166: a parameter list spanning several lines is joined, and its
    /// tail does not leak into the next entity's docstring.
    #[test]
    fn test_extract_vcc_multiline_function() {
        let src = "$Module qastd 3 \"QA\"\n\n$Function INT integer([STRING s], [INT fallback],\n\t[BOOL bool])\n\n$Function VOID log(STRING_LIST s)\n";
        let entities = extract_entities_vcc(src, "vmod_qastd.vcc", "test-repo");
        let integer = entities.iter().find(|e| e.name == "integer").unwrap();
        assert_eq!(
            integer.signature.as_deref(),
            Some("$Function INT integer([STRING s], [INT fallback], [BOOL bool])")
        );
        assert_eq!((integer.start_line, integer.end_line), (3, 4));
        let log = entities.iter().find(|e| e.name == "log").unwrap();
        assert_eq!(log.docstring, None);
        assert_eq!(log.start_line, 6);
    }

    /// Issue #171: a parenthesis inside a quoted default value neither opens
    /// nor closes the parameter list.
    #[test]
    fn test_extract_vcc_paren_in_quoted_default() {
        let src = "$Module qa 3 \"QA module\"\n\n$Function STRING wrap(STRING s, STRING open = \"(\")\n\n$Function VOID log(STRING s, STRING close = \")\",\n\tSTRING q = \"\\\"(\")\n$Object pool()\n";
        let entities = extract_entities_vcc(src, "vmod_qa.vcc", "test-repo");
        let spans: Vec<_> = entities
            .iter()
            .map(|e| (e.name.as_str(), e.start_line, e.end_line))
            .collect();
        assert_eq!(
            spans,
            [("qa", 1, 1), ("wrap", 3, 3), ("log", 5, 6), ("pool", 7, 7)]
        );
        let wrap = entities.iter().find(|e| e.name == "wrap").unwrap();
        assert_eq!(
            wrap.signature.as_deref(),
            Some("$Function STRING wrap(STRING s, STRING open = \"(\")")
        );
    }

    /// Issue #165: `$Event` is recorded on its module, `$Restrict` on the
    /// callable it follows, and `$Restrict` keeps the object open.
    #[test]
    fn test_extract_vcc_event_and_restrict() {
        let src = "$Module qaev 3 \"QA event module\"\n$Event qa_event_handler\n$Function VOID only_client()\n$Restrict client\n$Object box()\n$Method VOID .put()\n$Restrict vcl_recv  vcl_deliver\n$Method VOID .take()\n";
        let entities = extract_entities_vcc(src, "vmod_qaev.vcc", "test-repo");
        let sig = |name: &str| {
            entities
                .iter()
                .find(|e| e.name == name)
                .and_then(|e| e.signature.clone())
                .unwrap()
        };
        assert!(sig("qaev").ends_with(" $Event qa_event_handler"));
        assert_eq!(
            sig("only_client"),
            "$Function VOID only_client() $Restrict client"
        );
        assert_eq!(
            sig("put"),
            "$Method VOID .put() $Restrict vcl_recv vcl_deliver"
        );
        assert_eq!(sig("take"), "$Method VOID .take()");
        let take = entities.iter().find(|e| e.name == "take").unwrap();
        assert_eq!(take.fqn, "vcc:qaev::box::take");
    }

    #[test]
    fn test_extract_vcc_empty_source() {
        let entities = extract_entities_vcc("", "test.vcc", "test-repo");
        assert!(entities.is_empty());
    }
}
