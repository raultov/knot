//! HTTP endpoints served by JVM web frameworks (issue #33).
//!
//! JAX-RS (`@Path` + `@GET`/`@POST`/…) and Spring MVC (`@RequestMapping`,
//! `@GetMapping`/…) routing annotations on Java/Kotlin handler methods
//! become `HttpEndpoint` entities named `<METHOD> <path>` — the class-level
//! path joined with the method-level one — each routed to its handler by a
//! `ROUTES_TO` edge. Paths are relative to the application: the context
//! path (`server.servlet.context-path`, `@ApplicationPath`) is deployment
//! configuration and is not applied here: the indexer reads it from the
//! repository configuration ([`AppConfig`]) when it links the calls of
//! declarative ([`clients`]) and imperative ([`imperative`]) HTTP clients
//! to the endpoints (issue #46).

mod annotation;
mod clients;
mod config;
mod constants;
mod cross_file;
mod imperative;
mod repo_files;
#[cfg(test)]
mod tests;
mod value;

pub(crate) use clients::{extract_http_client_calls, resolve_http_client_calls};
pub(crate) use config::{AppConfig, is_app_config_file};
pub(crate) use constants::extract_string_constants;
pub(crate) use cross_file::resolve_cross_file_constants;
pub(crate) use imperative::extract_imperative_calls;
pub(crate) use repo_files::{declared_names, declared_package};

use annotation::{Annotation, JvmLanguage, eval_identifiers, parse_annotation};
use constants::{FileConstants, Scope};

use crate::models::{EntityKind, ParsedEntity, ReferenceIntent};

const JAXRS_VERBS: &[&str] = &["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];

/// Spring's verb-specific mappings.
const SPRING_MAPPINGS: &[(&str, &str)] = &[
    ("GetMapping", "GET"),
    ("PostMapping", "POST"),
    ("PutMapping", "PUT"),
    ("DeleteMapping", "DELETE"),
    ("PatchMapping", "PATCH"),
];

/// Type annotations marking a declarative HTTP *client* (OpenFeign,
/// MicroProfile REST Client, Spring HTTP interface): its routing
/// annotations describe the calls it makes, not endpoints it serves.
const CLIENT_MARKERS: &[&str] = &["FeignClient", "RegisterRestClient", "HttpExchange"];

/// Verb of a `@RequestMapping` without `method`: every HTTP method.
const ANY_METHOD: &str = "ANY";

/// One route a handler serves.
#[derive(Debug, PartialEq, Eq)]
struct Route {
    verb: String,
    path: String,
}

/// A Java/Kotlin method carrying annotations, with those of its type.
struct AnnotatedMethod<'a> {
    method: &'a ParsedEntity,
    owner: Option<&'a ParsedEntity>,
    class_annotations: Vec<Annotation<'a>>,
    method_annotations: Vec<Annotation<'a>>,
}

/// The annotated methods among one file's entities, whose annotations name its
/// `constants`.
fn annotated_methods<'a>(
    entities: &'a [ParsedEntity],
    constants: &'a FileConstants,
) -> impl Iterator<Item = AnnotatedMethod<'a>> {
    entities
        .iter()
        .filter(|e| matches!(e.kind, EntityKind::Method | EntityKind::KotlinMethod))
        .filter(|e| !e.decorators.is_empty())
        .map(move |method| {
            let owner = owner_type(method, entities);
            let owner_fqn = owner_fqn(method).unwrap_or_default();
            let scope = constants.in_type(owner_fqn, JvmLanguage::of(&method.language));
            AnnotatedMethod {
                method,
                owner,
                class_annotations: owner
                    .map(|t| annotations(&t.decorators, scope.outside()))
                    .unwrap_or_default(),
                method_annotations: annotations(&method.decorators, scope),
            }
        })
}

/// The annotations among `decorators`, whose names are seen from `scope`.
fn annotations<'a>(decorators: &[String], scope: Scope<'a>) -> Vec<Annotation<'a>> {
    decorators
        .iter()
        .filter_map(|d| parse_annotation(d, scope))
        .collect()
}

/// The `HttpEndpoint` entities of one file's handler methods.
pub(crate) fn extract_http_endpoints(
    entities: &[ParsedEntity],
    constants: &FileConstants,
) -> Vec<ParsedEntity> {
    annotated_methods(entities, constants)
        .filter(|annotated| {
            !annotated
                .class_annotations
                .iter()
                .any(|a| CLIENT_MARKERS.contains(&a.name.as_str()))
        })
        .flat_map(|annotated| {
            routes(&annotated)
                .into_iter()
                .map(|route| endpoint_entity(annotated.method, annotated.owner, &route))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The JAX-RS `@ApplicationPath` values among the annotations of a type of
/// `language`: the root path every endpoint of the application is served
/// under.
pub(crate) fn application_paths(language: &str, decorators: &[String]) -> Vec<String> {
    annotations(decorators, JvmLanguage::of(language).into())
        .iter()
        .filter(|a| a.name == "ApplicationPath")
        .filter_map(|a| a.strings(&["value"]))
        .flatten()
        .map(|path| normalize_path(&path))
        .collect()
}

/// The FQN of the type declaring `handler`.
fn owner_fqn(handler: &ParsedEntity) -> Option<&str> {
    handler.fqn.strip_suffix(&handler.name)?.strip_suffix('.')
}

/// The type declaring `handler`, among the entities of its file.
fn owner_type<'a>(
    handler: &ParsedEntity,
    entities: &'a [ParsedEntity],
) -> Option<&'a ParsedEntity> {
    let owner_fqn = owner_fqn(handler)?;
    entities.iter().find(|e| {
        e.fqn == owner_fqn
            && matches!(
                e.kind,
                EntityKind::Class
                    | EntityKind::Interface
                    | EntityKind::KotlinClass
                    | EntityKind::KotlinInterface
                    | EntityKind::KotlinObject
            )
    })
}

/// Every route of a handler: JAX-RS verbs with `@Path`, and Spring
/// mappings, each under its class-level base paths.
fn routes(annotated: &AnnotatedMethod<'_>) -> Vec<Route> {
    let AnnotatedMethod {
        class_annotations,
        method_annotations,
        ..
    } = annotated;
    let mut routes = jaxrs_routes(class_annotations, method_annotations);
    routes.extend(spring_routes(class_annotations, method_annotations));
    routes.dedup();
    routes
}

/// JAX-RS: a verb annotation is required; a method with `@Path` alone is a
/// sub-resource locator, not an endpoint.
fn jaxrs_routes(
    class_annotations: &[Annotation<'_>],
    method_annotations: &[Annotation<'_>],
) -> Vec<Route> {
    let verbs: Vec<&str> = method_annotations
        .iter()
        .filter_map(|a| JAXRS_VERBS.iter().find(|v| **v == a.name).copied())
        .collect();
    if verbs.is_empty() {
        return Vec::new();
    }
    let bases = paths_of(class_annotations, "Path", &["value"]);
    let subs = paths_of(method_annotations, "Path", &["value"]);
    combine(&verbs, &bases, &subs)
}

fn spring_routes(
    class_annotations: &[Annotation<'_>],
    method_annotations: &[Annotation<'_>],
) -> Vec<Route> {
    let bases = paths_of(class_annotations, "RequestMapping", &["value", "path"]);
    let mut routes = Vec::new();
    for annotation in method_annotations {
        let verbs: Vec<String> = match SPRING_MAPPINGS
            .iter()
            .find(|(name, _)| *name == annotation.name)
        {
            Some((_, verb)) => vec![verb.to_string()],
            None if annotation.name == "RequestMapping" => request_mapping_verbs(annotation),
            None => continue,
        };
        let subs = annotation
            .strings(&["value", "path"])
            .unwrap_or_else(|| vec![String::new()]);
        let verbs: Vec<&str> = verbs.iter().map(String::as_str).collect();
        routes.extend(combine(&verbs, &bases, &subs));
    }
    routes
}

/// `@RequestMapping(method = …)`'s verbs; [`ANY_METHOD`] without `method`.
fn request_mapping_verbs(annotation: &Annotation<'_>) -> Vec<String> {
    let verbs = annotation
        .arg(&["method"])
        .map(eval_identifiers)
        .unwrap_or_default();
    if verbs.is_empty() {
        vec![ANY_METHOD.to_string()]
    } else {
        verbs
    }
}

/// The paths of the first annotation named `name`, `[""]` without one.
fn paths_of(annotations: &[Annotation<'_>], name: &str, keys: &[&str]) -> Vec<String> {
    annotations
        .iter()
        .find(|a| a.name == name)
        .and_then(|a| a.strings(keys))
        .unwrap_or_else(|| vec![String::new()])
}

fn combine(verbs: &[&str], bases: &[String], subs: &[String]) -> Vec<Route> {
    let mut routes = Vec::new();
    for verb in verbs {
        for base in bases {
            for sub in subs {
                routes.push(Route {
                    verb: verb.to_string(),
                    path: normalize_path(&format!("{base}/{sub}")),
                });
            }
        }
    }
    routes
}

/// One leading `/`, no empty segments, no trailing `/`, and path variables
/// without their regular expression (`{id: [0-9]+}` → `{id}`).
pub(crate) fn normalize_path(raw: &str) -> String {
    let stripped = strip_variable_patterns(raw);
    let segments: Vec<&str> = stripped.split('/').filter(|s| !s.is_empty()).collect();
    format!("/{}", segments.join("/"))
}

fn strip_variable_patterns(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '{' {
            out.push(c);
            continue;
        }
        let mut name = String::new();
        let mut depth = 1usize;
        let mut in_pattern = false;
        for inner in chars.by_ref() {
            match inner {
                '{' => depth += 1,
                '}' if depth == 1 => break,
                '}' => depth -= 1,
                ':' if depth == 1 => in_pattern = true,
                _ if !in_pattern => name.push(inner),
                _ => {}
            }
        }
        out.push('{');
        out.push_str(name.trim());
        out.push('}');
    }
    out
}

fn endpoint_entity(
    handler: &ParsedEntity,
    owner: Option<&ParsedEntity>,
    route: &Route,
) -> ParsedEntity {
    let name = format!("{} {}", route.verb, route.path);
    let owner_name = owner.map_or_else(
        || handler.enclosing_class.clone().unwrap_or_default(),
        |t| t.name.clone(),
    );
    let handler_label = if owner_name.is_empty() {
        handler.name.clone()
    } else {
        format!("{owner_name}.{}", handler.name)
    };
    let mut docstring = format!("HTTP endpoint {name}, served by {handler_label}.");
    if let Some(doc) = &handler.docstring {
        docstring.push_str("\n\n");
        docstring.push_str(doc);
    }
    let mut endpoint = ParsedEntity::new(
        &name,
        EntityKind::HttpEndpoint,
        format!("{}[{name}]", handler.fqn),
        None,
        Some(docstring),
        handler.language.clone(),
        handler.file_path.clone(),
        handler.start_line,
        handler.start_line,
        handler.enclosing_class.clone(),
        handler.repo_name.clone(),
    );
    endpoint.enclosing_class_fqn = owner.map(|t| t.fqn.clone());
    endpoint.reference_intents.push(ReferenceIntent::RoutesTo {
        handler: handler.uuid,
        line: handler.start_line,
    });
    endpoint
}

/// `endpoint` under a new `<METHOD> <path>` name: FQN, docstring and UUID
/// follow; the route to the handler is kept.
fn rename_endpoint(endpoint: &ParsedEntity, name: &str) -> ParsedEntity {
    let handler_fqn = endpoint
        .fqn
        .strip_suffix(&format!("[{}]", endpoint.name))
        .unwrap_or(&endpoint.fqn);
    let docstring = endpoint
        .docstring
        .as_ref()
        .map(|doc| doc.replacen(&endpoint.name, name, 1));
    let mut renamed = ParsedEntity::new(
        name,
        EntityKind::HttpEndpoint,
        format!("{handler_fqn}[{name}]"),
        None,
        docstring,
        endpoint.language.clone(),
        endpoint.file_path.clone(),
        endpoint.start_line,
        endpoint.end_line,
        endpoint.enclosing_class.clone(),
        endpoint.repo_name.clone(),
    );
    renamed.enclosing_class_fqn = endpoint.enclosing_class_fqn.clone();
    renamed.import_scope = endpoint.import_scope.clone();
    renamed.reference_intents = endpoint.reference_intents.clone();
    renamed
}
