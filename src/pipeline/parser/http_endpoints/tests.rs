use super::annotation::{JvmLanguage, parse_annotation};
use super::{FileConstants, extract_string_constants, normalize_path};
use crate::models::{EntityKind, ParsedEntity, ReferenceIntent};
use crate::pipeline::parser::extractor::extract_entities;
use crate::pipeline::parser::test_utils::parse_kotlin_snippet;

fn extract(lang: &str, source: &str) -> Vec<ParsedEntity> {
    let (language, query, file) = match lang {
        "java" => (
            tree_sitter_java::LANGUAGE.into(),
            include_str!("../../../../queries/java.scm"),
            "src/Api.java",
        ),
        _ => (
            tree_sitter_kotlin_ng::LANGUAGE.into(),
            include_str!("../../../../queries/kotlin.scm"),
            "src/Api.kt",
        ),
    };
    extract_entities(source, language, query, lang, file, "test-repo").unwrap()
}

/// Sorted `<endpoint name> -> <handler FQN>` of every endpoint.
fn endpoints(lang: &str, source: &str) -> Vec<String> {
    let entities = extract(lang, source);
    let mut out: Vec<String> = entities
        .iter()
        .filter(|e| e.kind == EntityKind::HttpEndpoint)
        .map(|endpoint| {
            let handler = endpoint
                .reference_intents
                .iter()
                .find_map(|i| match i {
                    ReferenceIntent::RoutesTo { handler, .. } => {
                        entities.iter().find(|e| e.uuid == *handler)
                    }
                    _ => None,
                })
                .map_or("?", |h| h.fqn.as_str());
            format!("{} -> {handler}", endpoint.name)
        })
        .collect();
    out.sort();
    out
}

#[test]
fn test_parse_annotation_arguments() {
    let parse_annotation = |text: &str| parse_annotation(text, JvmLanguage::Java);
    let a =
        parse_annotation(r#"@PatchMapping(value = "/p/{id}", consumes = { "a", "b" })"#).unwrap();
    assert_eq!(a.name, "PatchMapping");
    assert_eq!(a.arg(&["value", "path"]), Some(r#""/p/{id}""#));
    assert_eq!(a.arg(&["consumes"]), Some(r#"{ "a", "b" }"#));
    let b = parse_annotation(r#"@javax.ws.rs.Path("/x, y")"#).unwrap();
    assert_eq!(b.name, "Path");
    assert_eq!(b.arg(&["value"]), Some(r#""/x, y""#));
    assert!(parse_annotation("@GET").unwrap().args.is_empty());
    assert!(parse_annotation("RestController").is_none());
}

#[test]
fn test_eval_strings_arrays_concatenation_and_constants() {
    let source = "package com.x\nconst val BASE = \"/api\"\n\
                  object Paths { const val ITEMS = \"/items\" }\n";
    let tree = parse_kotlin_snippet(source).unwrap();
    let constants = extract_string_constants(tree.root_node(), source.as_bytes(), "kotlin");
    let eval_strings = |expr: &str, constants: &FileConstants| {
        let scope = constants.in_type("com.x.Controller", JvmLanguage::Kotlin);
        let annotation = parse_annotation(&format!("@Path({expr})"), scope);
        annotation.unwrap().strings(&["value"]).unwrap()
    };
    assert_eq!(
        eval_strings(r#"{ "/a", "/b" }"#, &constants),
        vec!["/a", "/b"]
    );
    assert_eq!(eval_strings(r#"["/a"]"#, &constants), vec!["/a"]);
    assert_eq!(eval_strings(r#"BASE + "/x""#, &constants), vec!["/api/x"]);
    assert_eq!(
        eval_strings(r#"com.x.Paths.ITEMS + "/{id}""#, &constants),
        vec!["/items/{id}"]
    );
    assert_eq!(eval_strings(r#""$BASE/k""#, &constants), vec!["/api/k"]);
    assert_eq!(
        eval_strings(r#""${Paths.ITEMS}""#, &constants),
        vec!["/items"]
    );
    assert_eq!(
        eval_strings("[Other.MISSING, Other.BASE, com.y.Paths.ITEMS]", &constants),
        vec!["<Other.MISSING>", "<Other.BASE>", "<com.y.Paths.ITEMS>"]
    );
}

#[test]
fn test_normalize_path() {
    assert_eq!(normalize_path("api//items/"), "/api/items");
    assert_eq!(normalize_path("/"), "/");
    assert_eq!(normalize_path(""), "/");
    assert_eq!(normalize_path("/{id: [0-9]+}"), "/{id}");
    assert_eq!(normalize_path("/{code:[a-z]{3}}/x"), "/{code}/x");
}

/// JAX-RS: class `@Path` joined with method `@Path`, one endpoint per verb
/// annotation; a sub-resource locator (`@Path` without a verb) is not an
/// endpoint, and constants of the file (interface ones included) resolve.
#[test]
fn test_jaxrs_endpoints() {
    let source = r#"
package com.shop;

interface Paths {
    String ITEMS = "items";
}

@Path(Paths.ITEMS)
public class ItemsResource {
    private static final String BY_ID = "/{id: [0-9]+}";

    @GET
    public Response readAll() { return null; }

    @GET
    @Path(BY_ID)
    public Response read(@PathParam("id") long id) { return null; }

    @POST
    @PUT
    public Response write(Item item) { return null; }

    @Path("sub")
    public SubResource sub() { return null; }
}
"#;
    assert_eq!(
        endpoints("java", source),
        vec![
            "GET /items -> com.shop.ItemsResource.readAll",
            "GET /items/{id} -> com.shop.ItemsResource.read",
            "POST /items -> com.shop.ItemsResource.write",
            "PUT /items -> com.shop.ItemsResource.write",
        ]
    );
}

/// Spring MVC: class `@RequestMapping` base, verb-specific mappings,
/// `path`/`value` attributes, arrays and `@RequestMapping(method = …)`.
#[test]
fn test_spring_endpoints() {
    let source = r#"
package com.shop;

@RestController
@RequestMapping("/api")
public class OwnerController {
    @GetMapping({ "/owners", "/owners/" })
    public List<Owner> list() { return null; }

    @PostMapping(path = "/owners/{id}")
    public void save() {}

    @PatchMapping(value = "/owners/{id}", consumes = { "a", "b" })
    public void patch() {}

    @RequestMapping(value = "/legacy", method = { RequestMethod.GET, RequestMethod.HEAD })
    public void legacy() {}

    @RequestMapping("/any")
    public void any() {}

    @DeleteMapping
    public void deleteAll() {}

    public void helper() {}
}
"#;
    assert_eq!(
        endpoints("java", source),
        vec![
            "ANY /api/any -> com.shop.OwnerController.any",
            "DELETE /api -> com.shop.OwnerController.deleteAll",
            "GET /api/legacy -> com.shop.OwnerController.legacy",
            "GET /api/owners -> com.shop.OwnerController.list",
            "HEAD /api/legacy -> com.shop.OwnerController.legacy",
            "PATCH /api/owners/{id} -> com.shop.OwnerController.patch",
            "POST /api/owners/{id} -> com.shop.OwnerController.save",
        ]
    );
}

/// Declarative HTTP clients describe calls, not served endpoints.
#[test]
fn test_http_client_interfaces_are_not_endpoints() {
    let source = r#"
package com.shop;

@FeignClient(name = "items")
public interface ItemsClient {
    @GetMapping("/items")
    List<Item> items();
}

@RegisterRestClient
@Path("/stock")
public interface StockClient {
    @GET
    Stock stock();
}
"#;
    assert!(endpoints("java", source).is_empty());
}

/// Kotlin Spring: class annotations the grammar parses before the class,
/// array literals and `const val` (top level and companion) with templates.
#[test]
fn test_kotlin_spring_endpoints() {
    let source = r#"
package blog

const val API = "/api"

@RestController
@RequestMapping("$API/article")
class ArticleController(private val repository: ArticleRepository) {

    @GetMapping("/")
    fun findAll() = repository.findAllByOrderByAddedAtDesc()

    @GetMapping(SLUG)
    fun findOne(@PathVariable slug: String) = repository.findBySlug(slug)

    @PostMapping(value = ["/a", "/b"])
    fun post() {}

    companion object {
        const val SLUG = "/{slug}"
    }
}
"#;
    assert_eq!(
        endpoints("kotlin", source),
        vec![
            "GET /api/article -> blog.ArticleController.findAll",
            "GET /api/article/{slug} -> blog.ArticleController.findOne",
            "POST /api/article/a -> blog.ArticleController.post",
            "POST /api/article/b -> blog.ArticleController.post",
        ]
    );
}

/// The names of the endpoints of a controller holding `members`, in the order
/// of their handlers.
fn routes_of(lang: &str, header: &str, members: &str) -> Vec<String> {
    let source = format!("{header}\nclass Controller {{\n{members}\n}}\n");
    extract(lang, &source)
        .into_iter()
        .filter(|e| e.kind == EntityKind::HttpEndpoint)
        .map(|e| e.name)
        .collect()
}

/// Issue #272: a comment is no part of an annotation, whatever it holds: an
/// apostrophe, a comma, a parenthesis, a path of old.
#[test]
fn test_comments_in_annotations() {
    const JAVA: &str = r#"
    static final String BASE = /* don't */ "/base" /* it's, one */ + // isn't
        "/x";

    @GetMapping(/* don't cache */ "/owners") void a() {}
    @GetMapping(/* primary */ "/v1") void b() {}
    @GetMapping({
        "/first", // the main one, kept
        /* "/gone", */
        "/second" // it's (still) used
    }) void c() {}
    @GetMapping /* don't */ (value /* , */ = /* ( */ "/value", produces = "a/b" /* it's */) void d() {}
    @RequestMapping(path = "/verbs", method = { RequestMethod.GET, /* RequestMethod.PUT, */ RequestMethod.HEAD /* ' */ }) void e() {}
    @GetMapping("/files/*/meta") /* don't */ void f() {}
    @GetMapping("/a//b/*c*/" + '/' /* '"' */ + "d") void g() {}
    @GetMapping(BASE + /* it's */ "/y") void h() {}
    @GetMapping(/* don't */) void i() {}
    @GET @Path("{id}" /* it's */) void j() {}
"#;
    let header = "@Path(/* don't */ \"/rs\")\n@RequestMapping(// it's the root\n\"/api\")";
    assert_eq!(
        routes_of("java", header, JAVA),
        [
            "GET /api/owners",
            "GET /api/v1",
            "GET /api/first",
            "GET /api/second",
            "GET /api/value",
            "GET /api/verbs",
            "HEAD /api/verbs",
            "GET /api/files/*/meta",
            "GET /api/a/b/*c*/d",
            "GET /api/base/x/y",
            "GET /api",
            "GET /rs/{id}",
        ]
    );

    // Those of Kotlin nest.
    const KOTLIN: &str = r#"
    @GetMapping(/* don't /* it's one */ isn't, "/gone" */ "/nested") fun a() {}
    @GetMapping(["/first", // the main one, kept
        "/second" /* it's */]) fun b() {}
    @GetMapping(BASE + /* it's */ "/y") fun c() {}
"#;
    let header = "const val BASE = /* don't */ \"/base\" /* it's */ + /* , */ \"/x\" // isn't\n\
                  @RequestMapping(/* don't */ \"/api\")";
    assert_eq!(
        routes_of("kotlin", header, KOTLIN),
        [
            "GET /api/nested",
            "GET /api/first",
            "GET /api/second",
            "GET /api/base/x/y",
        ]
    );
}

/// Issue #275: a `$` is one in Java, whose strings have no templates. What is
/// between `${` and `}` is a property of the configuration.
#[test]
fn test_dollars_of_java() {
    const MEMBERS: &str = r#"
    static final String BATCH = "/$batch";
    static final String metadata = "wrong";

    @GetMapping("/$metadata") void a() {}
    @GetMapping(BATCH + "/$count") void b() {}
    @GetMapping("/a$/$$/b$c/$") void c() {}
    @GetMapping("/{id:[a-z]+$}/$x") void d() {}
    @GetMapping("/${api.base}/$x") void e() {}
    @GetMapping("/${metadata}") void f() {}
    @GetMapping("/caf\u00e9/\u0024x") void g() {}
    @GET @Path("/$meta") void h() {}
"#;
    assert_eq!(
        routes_of("java", "", MEMBERS),
        [
            "GET /$metadata",
            "GET /$batch/$count",
            "GET /a$/$$/b$c/$",
            "GET /{id}/$x",
            "GET /<api.base>/$x",
            "GET /<metadata>",
            "GET /café/$x",
            "GET /$meta",
        ]
    );
}

/// Issue #275: a `$` of Kotlin starts a template unless it is escaped, given as
/// a character, or there are fewer of them than before the string.
#[test]
fn test_dollars_of_kotlin() {
    const HEADER: &str = r#"
const val API = "/api"
const val BATCH = "/\$batch"
const val COUNT = $$"/$count$$API"
"#;
    const MEMBERS: &str = r#"
    @GetMapping("/k/\$esc") fun a() {}
    @GetMapping("$API/\$x/${API}") fun b() {}
    @GetMapping("/${'$'}char/${"$"}text") fun c() {}
    @GetMapping($$"/$many/$${API}/$$$API") fun d() {}
    @GetMapping("""$API/\d${'$'}""") fun e() {}
    @GetMapping($$"""/$raw/$$API""") fun f() {}
    @GetMapping("/$1/$/$$API") fun g() {}
    @GetMapping(BATCH + COUNT) fun h() {}
    @GetMapping("\${api.base}/x") fun i() {}
    @GetMapping($$"${api.base}/x") fun j() {}
    @GetMapping("/${API + "/x" + '/' + "y"}") fun k() {}
    @GetMapping("/$MISSING/${Missing.PART}") fun l() {}
"#;
    assert_eq!(
        routes_of("kotlin", HEADER, MEMBERS),
        [
            "GET /k/$esc",
            "GET /api/$x/api",
            "GET /$char/$text",
            "GET /$many/api/$/api",
            "GET /api/\\d$",
            "GET /$raw/api",
            "GET /$1/$/$/api",
            "GET /$batch/$count/api",
            "GET /<api.base>/x",
            "GET /<api.base>/x",
            "GET /api/x/y",
            "GET /<MISSING>/<Missing.PART>",
        ]
    );
}

/// Endpoints sit on their handler's line inside its type, so the CONTAINS
/// auto-link attaches them to it.
#[test]
fn test_endpoint_entity_shape() {
    let entities = extract(
        "java",
        "package com.shop;\n\n@Path(\"items\")\npublic class ItemsResource {\n    /** Lists items. */\n    @GET\n    public Response readAll() { return null; }\n}\n",
    );
    let endpoint = entities
        .iter()
        .find(|e| e.kind == EntityKind::HttpEndpoint)
        .unwrap();
    assert_eq!(endpoint.name, "GET /items");
    assert_eq!(endpoint.fqn, "com.shop.ItemsResource.readAll[GET /items]");
    assert_eq!(endpoint.enclosing_class.as_deref(), Some("ItemsResource"));
    assert_eq!(
        endpoint.enclosing_class_fqn.as_deref(),
        Some("com.shop.ItemsResource")
    );
    let handler = entities.iter().find(|e| e.name == "readAll").unwrap();
    assert_eq!(endpoint.start_line, handler.start_line);
    assert!(endpoint.docstring.as_deref().is_some_and(|d| {
        d.starts_with("HTTP endpoint GET /items, served by ItemsResource.readAll.")
    }));
}

/// Write `files` under a temporary repository root, parse the ones listed
/// in `parse` and return the sorted endpoint names.
fn parsed_endpoint_names(files: &[(&str, &str)], parse: &[&str]) -> Vec<String> {
    let root = tempfile::tempdir().unwrap();
    for (path, source) in files {
        let full = root.path().join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, source).unwrap();
    }
    let cfg = crate::pipeline::parser::ParseConfig {
        repo_root: root.path().to_path_buf(),
        repo_name: "test-repo".to_string(),
        ..Default::default()
    };
    let paths: Vec<std::path::PathBuf> = parse.iter().map(|p| root.path().join(p)).collect();
    let mut names: Vec<String> = crate::pipeline::parser::parse_files(&paths, &cfg)
        .into_iter()
        .filter(|e| e.kind == EntityKind::HttpEndpoint)
        .map(|e| e.name)
        .collect();
    names.sort();
    names
}

const PATHS_JAVA: (&str, &str) = (
    "src/main/java/com/shop/api/Paths.java",
    "package com.shop.api;\n\npublic final class Paths {\n    public static final String ROOT = \"/api\";\n    public static final String ITEMS = ROOT + \"/items\";\n}\n",
);

const RESOURCE_JAVA: (&str, &str) = (
    "src/main/java/com/shop/web/ItemsResource.java",
    "package com.shop.web;\n\nimport com.shop.api.Paths;\n\n@Path(Paths.ITEMS)\npublic class ItemsResource {\n    @GET\n    @Path(\"{id}\")\n    public Item read(long id) { return null; }\n\n    @DELETE\n    @Path(Missing.GONE)\n    public void gone() {}\n}\n",
);

/// Issue #33: a route constant declared in another file resolves through
/// the imports, whether that file is parsed in the same batch or only
/// found on disk (an incremental run that re-parses the resource alone).
/// A constant found nowhere keeps its placeholder.
#[test]
fn test_route_constants_from_other_files() {
    let expected = vec!["DELETE /api/items/<Missing.GONE>", "GET /api/items/{id}"];
    let files = [PATHS_JAVA, RESOURCE_JAVA];
    assert_eq!(
        parsed_endpoint_names(&files, &[PATHS_JAVA.0, RESOURCE_JAVA.0]),
        expected
    );
    assert_eq!(parsed_endpoint_names(&files, &[RESOURCE_JAVA.0]), expected);
}

/// Write `files` under a temporary repository root, parse the ones listed
/// in `parse`, and return the sorted endpoint names with the dependencies
/// the parse reported.
fn parse_with_dependencies(
    files: &[(&str, &str)],
    parse: &[&str],
) -> (Vec<String>, crate::pipeline::state::FileDependencies) {
    let root = tempfile::tempdir().unwrap();
    write_files(root.path(), files);
    parse_in(root.path(), parse)
}

fn write_files(root: &std::path::Path, files: &[(&str, &str)]) {
    for (path, source) in files {
        let full = root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, source).unwrap();
    }
}

/// Parse the files of `root` listed in `parse`, and return the sorted
/// endpoint names with the dependencies the parse reported.
fn parse_in(
    root: &std::path::Path,
    parse: &[&str],
) -> (Vec<String>, crate::pipeline::state::FileDependencies) {
    let (entities, dependencies) = parse_entities_in(root, parse);
    let mut names: Vec<String> = entities
        .into_iter()
        .filter(|entity| entity.kind == EntityKind::HttpEndpoint)
        .map(|entity| entity.name)
        .collect();
    names.sort();
    (names, dependencies)
}

/// Parse the files of `root` listed in `parse`, and return their entities
/// with the dependencies the parse reported.
fn parse_entities_in(
    root: &std::path::Path,
    parse: &[&str],
) -> (Vec<ParsedEntity>, crate::pipeline::state::FileDependencies) {
    use std::sync::{Arc, Mutex};

    let cfg = crate::pipeline::parser::ParseConfig {
        repo_root: root.to_path_buf(),
        repo_name: "test-repo".to_string(),
        ..Default::default()
    };
    let paths: Vec<std::path::PathBuf> = parse.iter().map(|p| root.join(p)).collect();
    let reported = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&reported);
    let callbacks = crate::pipeline::parser::ParseCallbacks {
        on_file_dependencies: Some(Arc::new(move |deps| *sink.lock().unwrap() = Some(deps))),
        ..Default::default()
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel(1024);
    crate::pipeline::parser::parse_files_stream(&paths, &cfg, tx, 2, Some(callbacks));
    let entities = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    let dependencies = reported.lock().unwrap().take().unwrap();
    (entities, dependencies)
}

fn dependency_set(files: &[&str]) -> std::collections::BTreeSet<String> {
    files.iter().map(|f| f.to_string()).collect()
}

/// Issue #74: each file's endpoints report the files they looked up route
/// constants in — the one found and, for a constant found nowhere, its owner
/// type, or itself as a Kotlin one outside any, which a file of any directory
/// may declare in its package (issue #105) — so that a change to one of
/// them re-parses the endpoint's file.
#[test]
fn test_route_constants_report_their_files() {
    let files = [PATHS_JAVA, RESOURCE_JAVA];
    let expected = [(
        RESOURCE_JAVA.0.to_string(),
        dependency_set(&[
            PATHS_JAVA.0,
            "jvm-package:com.shop.web#GONE",
            "jvm-package:com.shop.web#Missing",
        ]),
    )]
    .into_iter()
    .collect();
    for parse in [&[PATHS_JAVA.0, RESOURCE_JAVA.0][..], &[RESOURCE_JAVA.0][..]] {
        let (_, dependencies) = parse_with_dependencies(&files, parse);
        assert_eq!(dependencies, expected, "parsing {parse:?}");
    }
    // A file whose routes need no other file depends on none.
    let (names, dependencies) = parse_with_dependencies(&[PATHS_JAVA], &[PATHS_JAVA.0]);
    assert!(names.is_empty() && dependencies.is_empty());
}

const KOTLIN_ROUTES: (&str, &str) = (
    "src/main/kotlin/com/qa/kep/Routes.kt",
    "package com.qa.kep\n\nconst val VERSION = \"v3\"\nconst val V2 = \"v\" + \"2\"\n\nobject Routes {\n    const val HIDDEN = \"/hidden\"\n}\n",
);

const KOTLIN_SHARED: (&str, &str) = (
    "src/main/kotlin/com/qa/shared/Shared.kt",
    "package com.qa.shared\n\nconst val SHARED = \"shared\"\nconst val WILD = \"wild\"\n",
);

const KOTLIN_PATHS: (&str, &str) = (
    "src/main/kotlin/com/qa/shared/Paths.kt",
    "package com.qa.shared\n\nobject Paths {\n    const val MEMBER = \"member\"\n}\n",
);

const KOTLIN_CONTROLLER: (&str, &str) = (
    "src/main/kotlin/com/qa/kep/VersionController.kt",
    "package com.qa.kep\n\nimport com.qa.shared.SHARED\nimport com.qa.shared.SHARED as ALIAS\nimport com.qa.shared.Paths.MEMBER\nimport com.qa.other.*\nimport com.qa.shared.*\n\n@RestController\n@RequestMapping(\"/meta\")\nclass VersionController {\n    @GetMapping(\"/$VERSION/info\")\n    fun info(): String = \"\"\n\n    @GetMapping(\"/x/\" + V2)\n    fun legacy(): String = \"\"\n\n    @GetMapping(\"/$SHARED/$ALIAS/$MEMBER/$WILD\")\n    fun imported(): String = \"\"\n\n    @GetMapping(HIDDEN)\n    fun hidden(): String = \"\"\n}\n",
);

/// Issue #79: a bare Kotlin route constant resolves to a top-level
/// `const val` of the controller's package or of an imported one (single
/// import, alias, object member, on-demand import), whether its file is
/// parsed in the same batch or only found on disk. An object's constant is
/// not visible by its bare name.
#[test]
fn test_kotlin_top_level_route_constants_from_other_files() {
    let files = [
        KOTLIN_ROUTES,
        KOTLIN_SHARED,
        KOTLIN_PATHS,
        KOTLIN_CONTROLLER,
    ];
    let expected = vec![
        "GET /meta/<HIDDEN>",
        "GET /meta/shared/shared/member/wild",
        "GET /meta/v3/info",
        "GET /meta/x/v2",
    ];
    for parse in [
        &[
            KOTLIN_ROUTES.0,
            KOTLIN_SHARED.0,
            KOTLIN_PATHS.0,
            KOTLIN_CONTROLLER.0,
        ][..],
        &[KOTLIN_CONTROLLER.0][..],
    ] {
        let (names, dependencies) = parse_with_dependencies(&files, parse);
        assert_eq!(names, expected, "parsing {parse:?}");
        let deps = &dependencies[KOTLIN_CONTROLLER.0];
        for file in [KOTLIN_ROUTES.0, KOTLIN_SHARED.0, KOTLIN_PATHS.0] {
            assert!(deps.contains(file), "{file} missing from {deps:?}");
        }
        assert!(!deps.contains(KOTLIN_CONTROLLER.0), "{deps:?}");
    }
}

/// Issue #81: a bare Kotlin constant not found in the directory of a package
/// is a dependency, so a file that declares it there later, or in another
/// directory (issue #105), re-parses the controller. One that was found there
/// is not: its declaring file is.
#[test]
fn test_kotlin_top_level_lookup_reports_where_a_constant_may_be() {
    let (names, dependencies) = parse_with_dependencies(
        &[
            KOTLIN_ROUTES,
            KOTLIN_SHARED,
            KOTLIN_PATHS,
            KOTLIN_CONTROLLER,
        ],
        &[KOTLIN_CONTROLLER.0],
    );
    assert!(
        names.contains(&"GET /meta/<HIDDEN>".to_string()),
        "{names:?}"
    );
    let deps = &dependencies[KOTLIN_CONTROLLER.0];
    // HIDDEN is declared nowhere at top level: every package its lookup
    // looked in, that of the `com.qa.other.*` import included.
    for package in ["com.qa.kep", "com.qa.other", "com.qa.shared"] {
        let dep = format!("jvm-package:{package}#HIDDEN");
        assert!(deps.contains(&dep), "{dep} missing from {deps:?}");
    }

    // A constant found in its package's directory depends on its file only.
    let controller = (
        "src/main/kotlin/com/qa/kep/VersionController.kt",
        "package com.qa.kep\n\n@RestController\nclass VersionController {\n    @GetMapping(\"/$VERSION/info\")\n    fun info(): String = \"\"\n}\n",
    );
    let (names, dependencies) =
        parse_with_dependencies(&[KOTLIN_ROUTES, controller], &[controller.0]);
    assert_eq!(names, vec!["GET /v3/info"]);
    assert_eq!(
        dependencies[controller.0],
        dependency_set(&[KOTLIN_ROUTES.0])
    );
}

const STATIC_PATHS_JAVA: (&str, &str) = (
    "src/main/java/com/qa/st/ApiPaths.java",
    "package com.qa.st;\n\npublic final class ApiPaths {\n    public static final String BASE = \"/api/v1\";\n    public static final String ITEMS = \"/items\";\n}\n",
);

const STATIC_MORE_JAVA: (&str, &str) = (
    "src/main/java/com/qa/st/More.java",
    "package com.qa.st;\n\npublic interface More {\n    String EXTRA = \"/extra\";\n}\n",
);

const STATIC_ORDERS_JAVA: (&str, &str) = (
    "src/main/java/com/qa/st/web/OrderController.java",
    "package com.qa.st.web;\n\nimport static com.qa.st.ApiPaths.BASE;\n\n@RestController\n@RequestMapping(BASE + \"/orders\")\npublic class OrderController {\n    @GetMapping(\"/{id}\")\n    public String read(@PathVariable long id) { return \"\"; }\n}\n",
);

const STATIC_ITEMS_JAVA: (&str, &str) = (
    "src/main/java/com/qa/st/web/ItemController.java",
    "package com.qa.st.web;\n\nimport static com.qa.st.More.*;\nimport static com.qa.st.ApiPaths.*;\n\n@RestController\n@RequestMapping(ITEMS)\npublic class ItemController {\n    @GetMapping\n    public String list() { return \"\"; }\n\n    @GetMapping(EXTRA)\n    public String extra() { return \"\"; }\n\n    @GetMapping(NONE)\n    public String none() { return \"\"; }\n}\n",
);

/// Issue #80: a bare Java route constant resolves through a single static
/// import or a static import on demand, whether the constants file is
/// parsed in the same batch or only found on disk, and that file is a
/// dependency of the controller. A name no import brings in keeps its
/// placeholder.
#[test]
fn test_java_route_constants_from_static_imports() {
    let files = [
        STATIC_PATHS_JAVA,
        STATIC_MORE_JAVA,
        STATIC_ORDERS_JAVA,
        STATIC_ITEMS_JAVA,
    ];
    let expected = vec![
        "GET /api/v1/orders/{id}",
        "GET /items",
        "GET /items/<NONE>",
        "GET /items/extra",
    ];
    for parse in [
        &[
            STATIC_PATHS_JAVA.0,
            STATIC_MORE_JAVA.0,
            STATIC_ORDERS_JAVA.0,
            STATIC_ITEMS_JAVA.0,
        ][..],
        &[STATIC_ORDERS_JAVA.0, STATIC_ITEMS_JAVA.0][..],
    ] {
        let (names, dependencies) = parse_with_dependencies(&files, parse);
        assert_eq!(names, expected, "parsing {parse:?}");
        assert_eq!(
            dependencies[STATIC_ORDERS_JAVA.0],
            dependency_set(&[STATIC_PATHS_JAVA.0]),
            "parsing {parse:?}"
        );
        let items = &dependencies[STATIC_ITEMS_JAVA.0];
        for file in [STATIC_PATHS_JAVA.0, STATIC_MORE_JAVA.0] {
            assert!(items.contains(file), "{file} missing from {items:?}");
        }
    }
}

const FACADE_FILES: &[(&str, &str)] = &[
    (
        "src/main/kotlin/com/qa/api/Routes.kt",
        "package com.qa.api\n\nconst val ITEMS = \"/items\"\nconst val ORDERS = \"$ITEMS/orders\"\n\nobject Hidden {\n    const val INNER = \"/inner\"\n}\n",
    ),
    // Before `Routes.kt`, with a constant of its own under one of its names,
    // which no other file sees.
    (
        "src/main/kotlin/com/qa/api/Extra.kt",
        "package com.qa.api\n\nprivate const val ITEMS = \"/private\"\nconst val EXTRA = \"/extra$ITEMS\"\n",
    ),
    (
        "src/main/kotlin/com/qa/api/named.kt",
        "// The API\n@file:Suppress(\"unused\")\n@file:JvmName(/* it's */ \"Named\")\npackage com.qa.api\n\nconst val USERS = \"/users\"\n",
    ),
    (
        "src/main/kotlin/com/qa/api/parts.kt",
        "@file:[JvmName(\"Parts\") JvmMultifileClass]\n\npackage com.qa.api\n\nconst val PART = \"/part\"\n",
    ),
    // Nor is a directory that of its package.
    (
        "src/main/kotlin/1-api.v2.kt",
        "package com.qa.api\n\nconst val DATED = \"/dated\"\n",
    ),
    ("src/main/kotlin/Root.kt", "const val ROOT = \"/root\"\n"),
];

const FACADE_SAME_JAVA: (&str, &str) = (
    "src/main/java/com/qa/api/SameController.java",
    r#"package com.qa.api;
@RestController
public class SameController {
    @GetMapping(RoutesKt.ITEMS) void a() {}
    @GetMapping(RoutesKt.ORDERS + "/{id}") void b() {}
    @GetMapping(ExtraKt.EXTRA) void c() {}
    @GetMapping(ExtraKt.ITEMS) void d() {}
    @GetMapping(Named.USERS) void e() {}
    @GetMapping(Parts.PART) void f() {}
    @GetMapping(_1_api_v2Kt.DATED) void g() {}
}
"#,
);

const FACADE_IMPORT_JAVA: (&str, &str) = (
    "src/main/java/com/qa/web/ImportController.java",
    r#"package com.qa.web;
import com.qa.api.RoutesKt;
import static com.qa.api.RoutesKt.ORDERS;
import static com.qa.api.Named.*;
@RestController
@RequestMapping("/web")
public class ImportController {
    @GetMapping(RoutesKt.ITEMS) void a() {}
    @GetMapping(ORDERS) void b() {}
    @GetMapping(USERS) void c() {}
    @GetMapping(com.qa.api.ExtraKt.EXTRA) void d() {}
}
"#,
);

const FACADE_ROOT_JAVA: (&str, &str) = (
    "src/main/java/RootController.java",
    "@RestController\npublic class RootController {\n    @GetMapping(RootKt.ROOT) void a() {}\n}\n",
);

/// What names no constant: another class, one whose name is given by an
/// annotation, a member of an object, and all of them from Kotlin.
const FACADE_WRONG: [(&str, &str); 2] = [
    (
        "src/main/java/com/qa/api/WrongController.java",
        r#"package com.qa.api;
@RestController
@RequestMapping("/wrong")
public class WrongController {
    @GetMapping(OtherKt.ITEMS) void a() {}
    @GetMapping(NamedKt.USERS) void b() {}
    @GetMapping(RoutesKt.INNER) void c() {}
}
"#,
    ),
    (
        "src/main/kotlin/com/qa/api/KotlinController.kt",
        r#"package com.qa.api
@RestController
@RequestMapping("/kotlin")
class KotlinController {
    @GetMapping(RoutesKt.ITEMS) fun a() {}
    @GetMapping(ORDERS) fun b() {}
}
"#,
    ),
];

/// Issue #274: Java names a top-level constant of Kotlin after the class its
/// file is compiled to, `RoutesKt` for `Routes.kt` unless the file says
/// another, whether that file is parsed in the same batch or only found on
/// disk. That file is a dependency of the controller.
#[test]
fn test_java_route_constants_from_kotlin_files() {
    let controllers = [
        FACADE_SAME_JAVA,
        FACADE_IMPORT_JAVA,
        FACADE_ROOT_JAVA,
        FACADE_WRONG[0],
        FACADE_WRONG[1],
    ];
    let files = [FACADE_FILES, &controllers].concat();
    let paths = |files: &[(&'static str, &str)]| files.iter().map(|f| f.0).collect::<Vec<_>>();
    for parse in [paths(&files), paths(&controllers)] {
        let (names, dependencies) = parse_with_dependencies(&files, &parse);
        assert_eq!(
            names,
            [
                "GET /<ExtraKt.ITEMS>",
                "GET /dated",
                "GET /extra/private",
                "GET /items",
                "GET /items/orders/{id}",
                "GET /kotlin/<RoutesKt.ITEMS>",
                "GET /kotlin/items/orders",
                "GET /part",
                "GET /root",
                "GET /users",
                "GET /web/extra/private",
                "GET /web/items",
                "GET /web/items/orders",
                "GET /web/users",
                "GET /wrong/<NamedKt.USERS>",
                "GET /wrong/<OtherKt.ITEMS>",
                "GET /wrong/<RoutesKt.INNER>",
            ],
            "parsing {parse:?}"
        );
        for (controller, constants) in [
            (FACADE_SAME_JAVA.0, "src/main/kotlin/com/qa/api/Routes.kt"),
            (FACADE_SAME_JAVA.0, "src/main/kotlin/1-api.v2.kt"),
            (FACADE_IMPORT_JAVA.0, "src/main/kotlin/com/qa/api/Routes.kt"),
            (FACADE_IMPORT_JAVA.0, "src/main/kotlin/com/qa/api/named.kt"),
            (FACADE_ROOT_JAVA.0, "src/main/kotlin/Root.kt"),
        ] {
            let files = &dependencies[controller];
            assert!(files.contains(constants), "{controller}: {files:?}");
        }
    }
}

const FOREIGN_API: (&str, &str) = (
    "src/main/java/com/qa/Api.java",
    r#"package com.qa;
public final class Api {
    public static final String SERVICE = "items-service";
    public static final String HOST = "http://items-host/v1";
    public static final String BASE = "/api";
    public static final String ITEMS = "/api-items";
}
"#,
);

/// Declares the names of `Api` too, but under other types.
const FOREIGN_JAVA: (&str, &str) = (
    "src/main/java/com/qa/ItemController.java",
    r#"package com.qa;
@RestController
@RequestMapping(Api.BASE)
public class ItemController extends Base {
    static final String BASE = "/own";
    static final String ROOT = Api.BASE + "/root";
    static final String DEEP = ROOT + "/deep";
    static final class Headers { static final String ITEMS = "X-Items"; }
    @GetMapping(Api.BASE + "/a") void a() {}
    @GetMapping(com.qa.Api.BASE + "/b") void b() {}
    @GetMapping(Api.ITEMS + "/c") void c() {}
    @GetMapping(ROOT) void d() {}
    @GetMapping(ItemController.DEEP) void e() {}
    @GetMapping(BASE + "/f") void f() {}
    @GetMapping(com.qa.ItemController.BASE + "/g") void g() {}
    @GetMapping(ItemController.Headers.ITEMS + "/h") void h() {}
    @GetMapping(ItemController.THINGS + Routes.NOTED + "/i") void i() {}
    @GetMapping(ItemController.ITEMS + "/j") void j() {}
}
interface Paths { String THINGS = "/things"; }
class Base implements Paths {}
@interface Routes { String NOTED = "/noted"; }
"#,
);

const FOREIGN_KOTLIN: (&str, &str) = (
    "src/main/kotlin/com/qa/KotlinController.kt",
    r#"package com.qa
import com.qa.Api as Renamed
const val TOP = "/top"
@RestController
@RequestMapping("/kotlin")
class KotlinController {
    @GetMapping(Api.BASE + "/a") fun a() {}
    @GetMapping("${com.qa.Api.BASE}/b") fun b() {}
    @GetMapping(Renamed.BASE + "/c") fun c() {}
    @GetMapping("$ROOT/d") fun d() {}
    @GetMapping(Companion.BASE + "/e") fun e() {}
    @GetMapping(KotlinController.Companion.BASE + "/f") fun f() {}
    @GetMapping(Named.Paths.NAMED + "/g") fun g() {}
    @GetMapping(com.qa.TOP + "/h") fun h() {}
    companion object {
        const val BASE = "/own"
        const val ROOT = "${Api.BASE}/root"
    }
}
class Named { companion object Paths { const val NAMED = "/named" } }
"#,
);

/// Types of the file have the name of the other, or that of one another.
const FOREIGN_NESTED: (&str, &str) = (
    "src/main/java/com/qa/web/NestedController.java",
    r#"package com.qa.web;
@RestController
@RequestMapping("/nested")
public class NestedController {
    static final class Api { static final String BASE = "/own"; }
    static final class V1 { static final class Paths { static final String BASE = "/v1"; } }
    static final class V2 { static final class Paths { static final String BASE = "/v2"; } }
    @GetMapping(com.qa.Api.BASE + "/a") void a() {}
    @GetMapping(Api.BASE + "/b") void b() {}
    @GetMapping(NestedController.Api.BASE + "/c") void c() {}
    @GetMapping(com.qa.web.NestedController.Api.BASE + "/d") void d() {}
    @GetMapping(V1.Paths.BASE + "/e") void e() {}
    @GetMapping(V2.Paths.BASE + "/f") void f() {}
}
"#,
);

/// Another file whose constant is built from that of a third one.
const FOREIGN_CHAIN: [(&str, &str); 2] = [
    (
        "src/main/java/com/qa/Chained.java",
        r#"package com.qa;
public final class Chained {
    static final String BASE = "/chained";
    static final String ITEMS = Api.BASE + "/items";
}
"#,
    ),
    (
        "src/main/java/com/qa/ChainController.java",
        r#"package com.qa;
@RestController
@RequestMapping("/chain")
public class ChainController {
    @GetMapping(Chained.ITEMS) void a() {}
    @GetMapping(Chained.BASE) void b() {}
}
"#,
    ),
];

/// Issue #279: a constant named by its type is never one of another type of
/// the file, whatever the name of that type is written with. It is looked for
/// in the other files, for what a constant of the file is built from too, as
/// it is when the file has no constant of that name.
#[test]
fn test_constants_named_by_a_type_of_another_file() {
    let controllers = [FOREIGN_JAVA, FOREIGN_KOTLIN, FOREIGN_NESTED];
    let files = [&[FOREIGN_API], &controllers[..], &FOREIGN_CHAIN].concat();
    let paths = |files: &[(&'static str, &str)]| files.iter().map(|f| f.0).collect::<Vec<_>>();
    let mut alone = paths(&controllers);
    alone.push(FOREIGN_CHAIN[1].0);
    for parse in [paths(&files), alone] {
        let (names, dependencies) = parse_with_dependencies(&files, &parse);
        assert_eq!(
            names,
            [
                "GET /api/<ItemController.ITEMS>/j",
                "GET /api/X-Items/h",
                "GET /api/api-items/c",
                "GET /api/api/a",
                "GET /api/api/b",
                "GET /api/api/root",
                "GET /api/api/root/deep",
                "GET /api/own/f",
                "GET /api/own/g",
                "GET /api/things/noted/i",
                "GET /chain/api/items",
                "GET /chain/chained",
                "GET /kotlin/api/a",
                "GET /kotlin/api/b",
                "GET /kotlin/api/c",
                "GET /kotlin/api/root/d",
                "GET /kotlin/named/g",
                "GET /kotlin/own/e",
                "GET /kotlin/own/f",
                "GET /kotlin/top/h",
                "GET /nested/api/a",
                "GET /nested/own/b",
                "GET /nested/own/c",
                "GET /nested/own/d",
                "GET /nested/v1/e",
                "GET /nested/v2/f",
            ],
            "parsing {parse:?}"
        );
        for (controller, _) in controllers {
            let files = &dependencies[controller];
            assert!(files.contains(FOREIGN_API.0), "{controller}: {files:?}");
        }
    }
}

/// Two types of the other file may have one name: the import tells which.
/// They are found when the controllers alone are parsed too (issue #284).
#[test]
fn test_constants_of_types_nested_in_another_file() {
    let files = [
        (
            "src/main/java/com/qa/Paths.java",
            r#"package com.qa;
public final class Paths {
    static class Health { static final String LIVE = "/live"; }
    static final class V1 {
        static final class Items extends Health { static final String ALL = "/v1/items"; }
    }
    static final class V2 {
        static final class Items { static final String ALL = "/v2/items"; }
    }
}
"#,
        ),
        (
            "src/main/java/com/qa/First.java",
            r#"package com.qa;
import com.qa.Paths.V1.Items;
@RestController
public class First {
    @GetMapping(Items.ALL) void a() {}
    @GetMapping(Items.LIVE) void b() {}
}
"#,
        ),
        (
            "src/main/java/com/qa/Second.java",
            r#"package com.qa;
import static com.qa.Paths.V2.Items.ALL;
@RestController
public class Second {
    @GetMapping(ALL + "/second") void a() {}
}
"#,
        ),
    ];
    let all: Vec<&str> = files.iter().map(|(path, _)| *path).collect();
    for parse in [&all[..], &all[1..]] {
        assert_eq!(
            parsed_endpoint_names(&files, parse),
            ["GET /live", "GET /v1/items", "GET /v2/items/second"],
            "parsing {parse:?}"
        );
    }
}

const NESTED_JAVA: &str = r#"package com.qa.api;
public final class ApiPaths {
    static final String ROOT = "/root";
    public static final class Items {
        public static final String ALL = ROOT + "/items";
        public interface One { String BY_ID = ALL + "/{id}"; }
    }
}
"#;

const NESTED_KOTLIN: &str = r#"package com.qa.api
object Routes {
    object Items { const val ALL = "/root/items" }
}
class Holder {
    companion object { const val ALL = "/root/items" }
}
"#;

/// The ways a file of another package has of naming a constant of a type
/// nested in another: its imports, and the name.
const NESTED_NAMES: &[(&str, &str, &str)] = &[
    ("java", "com.qa.api.ApiPaths.Items", "Items.ALL"),
    ("java", "static com.qa.api.ApiPaths.Items.ALL", "ALL"),
    ("java", "static com.qa.api.ApiPaths.Items.*", "ALL"),
    ("java", "com.qa.api.ApiPaths", "ApiPaths.Items.ALL"),
    ("java", "com.qa.api.*", "ApiPaths.Items.ALL"),
    ("java", "com.qa.api.ApiPaths.*", "Items.ALL"),
    ("java", "static com.qa.api.ApiPaths.Items", "Items.ALL"),
    ("java", "static com.qa.api.ApiPaths.*", "Items.ALL"),
    ("java", "java.util.List", "com.qa.api.ApiPaths.Items.ALL"),
    ("kotlin", "com.qa.api.ApiPaths.Items", "Items.ALL"),
    ("kotlin", "com.qa.api.Routes.Items", "Items.ALL"),
    ("kotlin", "com.qa.api.Routes.Items.ALL", "ALL"),
    ("kotlin", "com.qa.api.Routes", "Routes.Items.ALL"),
    ("kotlin", "com.qa.api.*", "Routes.Items.ALL"),
    ("kotlin", "com.qa.api.Routes as Named", "Named.Items.ALL"),
    ("kotlin", "java.util.List", "com.qa.api.Routes.Items.ALL"),
    ("kotlin", "com.qa.api.Holder", "Holder.Companion.ALL"),
    ("kotlin", "com.qa.api.Holder.Companion.ALL", "ALL"),
];

/// Issue #284: a constant of a type nested in another file is found however
/// it is named, whether that file is parsed in the same batch or only found
/// on disk, in the directory of its package or in another one. That file is a
/// dependency of the controller.
#[test]
fn test_nested_types_of_another_file_are_named_through_any_import() {
    for (at_java, at_kotlin) in [
        (
            "src/main/java/com/qa/api/ApiPaths.java",
            "src/main/kotlin/com/qa/api/Routes.kt",
        ),
        ("shared/ApiPaths.java", "shared/Constants.kt"),
    ] {
        for (language, import, name) in NESTED_NAMES {
            let (end, function, extension) = match *language {
                "java" => (";", "String all() { return \"\"; }", "java"),
                _ => ("", "fun all() = \"\"", "kt"),
            };
            let controller = format!("src/main/{language}/com/qa/web/Controller.{extension}");
            let source = format!(
                "package com.qa.web{end}\nimport {import}{end}\n@RestController\n\
                 class Controller {{\n    @GetMapping({name}) {function}\n}}\n"
            );
            let files = [
                (at_java, NESTED_JAVA),
                (at_kotlin, NESTED_KOTLIN),
                (&controller, &source),
            ];
            for parse in [&[at_java, at_kotlin, &controller][..], &[&controller]] {
                let (names, dependencies) = parse_with_dependencies(&files, parse);
                let of = format!("{name}, import {import}, parsing {parse:?}");
                assert_eq!(names, ["GET /root/items"], "{of}");
                let files = &dependencies[&controller];
                assert!(
                    files.contains(at_java) || files.contains(at_kotlin),
                    "{of}: {files:?}"
                );
            }
        }
    }
}

/// Issue #284: what is found nowhere may be brought by a file declaring the
/// type or the one around it.
#[test]
fn test_nested_types_found_nowhere_report_where_they_may_be() {
    let controller = (
        "src/main/java/com/qa/web/Controller.java",
        r#"package com.qa.web;
@RestController
class Controller { @GetMapping(Missing.Items.One.ALL) void all() {} }
"#,
    );
    let (names, dependencies) = parse_with_dependencies(&[controller], &[controller.0]);
    assert_eq!(names, ["GET /<Missing.Items.One.ALL>"]);
    assert_eq!(
        dependencies[controller.0],
        dependency_set(&[
            "jvm-package:com.qa.web#Missing",
            "jvm-package:com.qa.web.Missing#Items",
            "jvm-package:com.qa.web.Missing.Items#One",
        ])
    );
}

/// The types of a file, and another file, have constants of one name.
const SCOPES_JAVA: (&str, &str) = (
    "src/main/java/com/qa/web/Scopes.java",
    r#"package com.qa.web;
import static com.qa.Api.BASE;
import static com.qa.Api.ITEMS;
import static com.qa.web.Own.Paths.OWN;
@RestController
@RequestMapping(BASE)
class Top {
    static final String BASE = "/top";
    @GetMapping(BASE) void a() {}
}
@RestController
class Nested {
    static class Headers { static final String ITEMS = "X-Items"; }
    static final String ALL = ITEMS + "/all";
    @GetMapping(ITEMS) void a() {}
    @GetMapping(ALL) void b() {}
    @GetMapping(Headers.ITEMS) void c() {}
}
class Outer {
    static final String BASE = "/outer";
    @RestController
    @RequestMapping(BASE)
    static class Hiding {
        static final String BASE = "/hiding";
        @GetMapping(BASE) void a() {}
        @GetMapping(Outer.BASE + Hiding.BASE) void b() {}
    }
    @RestController
    static class Seeing { @GetMapping(BASE) void a() {} }
    @RestController
    static class Extending extends Parent {
        @GetMapping(BASE) void a() {}
        @GetMapping(Paths.ALL) void b() {}
    }
    @RestController
    static class Implementing implements Rooted { @GetMapping(BASE) void a() {} }
    @RestController
    static class Skipping extends Secret { @GetMapping(BASE) void a() {} }
}
class Parent extends Grandparent { static class Paths { static final String ALL = BASE + "/all"; } }
class Grandparent { static final String BASE = "/grandparent"; }
interface Rooted { String BASE = "/rooted"; }
class Secret { private static final String BASE = "/secret"; }
@RestController
class V1 {
    static class Paths { static final String ALL = ROOT + "/v1"; }
    static final String ROOT = "/first";
    @GetMapping(Paths.ALL) void a() {}
}
@RestController
class V2 {
    static class Paths { static final String ALL = ROOT + "/v2"; }
    static final String ROOT = "/second";
    @GetMapping(Paths.ALL) void a() {}
}
@RestController
@RequestMapping(OWN)
class Own {
    static class Paths { static final String OWN = "/own"; }
    @GetMapping("/a") void a() {}
}
"#,
);

const SCOPES_KOTLIN: (&str, &str) = (
    "src/main/kotlin/com/qa/kt/Scopes.kt",
    r#"package com.qa.kt
import com.qa.Api.BASE
import com.qa.Api.ITEMS
import com.qa.kt.Own.Companion.OWN
import com.qa.kt.Own.Companion.OWN as MINE
const val ITEMS = "/file"
const val TOP = "/top"
@RestController
@RequestMapping(BASE)
class First {
    @GetMapping("$BASE/a") fun a() {}
    @GetMapping(ITEMS) fun b() {}
    companion object { const val BASE = "/first" }
}
@RestController
class Second {
    @GetMapping(BASE + "/a") fun a() {}
    @GetMapping("${Second.BASE}/$NAME") fun b() {}
    companion object {
        private const val BASE = "/second"
        const val NAME = "$BASE-name"
    }
}
open class Parent {
    object Paths { const val ALL = "$ROOT/all" }
    companion object {
        const val ROOT = "/parent"
        private const val TOP = "/secret"
    }
}
interface Rooted { companion object { const val TOP = "/rooted" } }
@RestController
class Third : Parent(), Rooted {
    @GetMapping(ROOT) fun a() {}
    @GetMapping(TOP) fun b() {}
    @GetMapping(Paths.ALL) fun c() {}
}
@RestController
class Fourth {
    @GetMapping(TOP + ALL) fun a() {}
    companion object : Parent() { const val ALL = "$ROOT/fourth" }
}
@RestController
@RequestMapping("$OWN/$MINE")
class Own {
    @GetMapping("/a") fun a() {}
    companion object { const val OWN = "/own" }
}
"#,
);

/// The route of each handler of the files of `root` listed in `parse`.
fn routes_in(root: &std::path::Path, parse: &[&str]) -> Vec<String> {
    let (entities, _) = parse_entities_in(root, parse);
    let endpoints = entities
        .into_iter()
        .filter(|e| e.kind == EntityKind::HttpEndpoint);
    let mut routes: Vec<String> = endpoints.map(|e| e.fqn).collect();
    routes.sort();
    routes
}

/// Issue #283: a name is that of the type it is written in, of one this has
/// the constants of or of one around it, before those the file imports: what
/// `javac` and `kotlinc` give each handler. The annotations of a type are
/// outside it.
#[test]
fn test_constants_are_named_from_where_they_are_written() {
    let root = tempfile::tempdir().unwrap();
    let files = [FOREIGN_API, SCOPES_JAVA, SCOPES_KOTLIN];
    write_files(root.path(), &files);
    let all = files.map(|(path, _)| path);
    for parse in [&all[..], &all[1..]] {
        assert_eq!(
            routes_in(root.path(), parse),
            [
                "com.qa.kt.First.a[GET /api/first/a]",
                "com.qa.kt.First.b[GET /api/api-items]",
                "com.qa.kt.Fourth.a[GET /top/parent/fourth]",
                "com.qa.kt.Own.a[GET /own/own/a]",
                "com.qa.kt.Second.a[GET /second/a]",
                "com.qa.kt.Second.b[GET /second/second-name]",
                "com.qa.kt.Third.a[GET /parent]",
                "com.qa.kt.Third.b[GET /top]",
                "com.qa.kt.Third.c[GET /parent/all]",
                "com.qa.web.Nested.a[GET /api-items]",
                "com.qa.web.Nested.b[GET /api-items/all]",
                "com.qa.web.Nested.c[GET /X-Items]",
                "com.qa.web.Outer.Extending.a[GET /grandparent]",
                "com.qa.web.Outer.Extending.b[GET /grandparent/all]",
                "com.qa.web.Outer.Hiding.a[GET /outer/hiding]",
                "com.qa.web.Outer.Hiding.b[GET /outer/outer/hiding]",
                "com.qa.web.Outer.Implementing.a[GET /rooted]",
                "com.qa.web.Outer.Seeing.a[GET /outer]",
                "com.qa.web.Outer.Skipping.a[GET /outer]",
                "com.qa.web.Own.a[GET /own/a]",
                "com.qa.web.Top.a[GET /api/top]",
                "com.qa.web.V1.a[GET /first/v1]",
                "com.qa.web.V2.a[GET /second/v2]",
            ],
            "parsing {parse:?}"
        );
    }
}

/// Constants the types of two files, the last ones, inherit from those of the
/// others, which declare more of the same names.
const HEIRS: [(&str, &str); 7] = [
    (
        "src/main/java/com/qa/base/JavaBase.java",
        r#"package com.qa.base;
public class JavaBase {
    public static final String BASE = "/java-base";
    private static final String HIDDEN = "/hidden";
}
"#,
    ),
    (
        "src/main/java/com/qa/base/JavaPaths.java",
        r#"package com.qa.base;
public interface JavaPaths { String ITEMS = "/java-items"; }
"#,
    ),
    (
        "src/main/java/com/qa/base/Others.java",
        r#"package com.qa.base;
public interface Others { String BASE = "/other", HIDDEN = "/other-hidden", ITEMS = "/other-items"; }
"#,
    ),
    (
        "src/main/kotlin/com/qa/base/KotlinBase.kt",
        r#"package com.qa.base
open class KotlinRoot { companion object { const val ROOT = "/kotlin-root" } }
open class KotlinBase : KotlinRoot() { companion object { const val BASE = "/kotlin-base" } }
interface KotlinPaths { companion object { const val ITEMS = "/kotlin-items" } }
"#,
    ),
    (
        "src/main/kotlin/com/qa/kt/Constants.kt",
        r#"package com.qa.kt
const val BASE = "/package"
const val HIDDEN = "/package-hidden"
const val ITEMS = "/package-items"
"#,
    ),
    (
        "src/main/java/com/qa/web/Heirs.java",
        r#"package com.qa.web;
import com.qa.base.*;
import static com.qa.base.Others.*;
@RestController
@RequestMapping("/java")
class FromJava extends JavaBase implements JavaPaths {
    static class Headers { static final String BASE = "X-Base", ITEMS = "X-Items"; }
    static final String ALL = BASE + "/all";
    @GetMapping(BASE) void a() {}
    @GetMapping(ITEMS) void b() {}
    @GetMapping(HIDDEN) void c() {}
    @GetMapping(ALL) void d() {}
    @RestController
    static class Inner { @GetMapping(ITEMS) void a() {} }
}
class Middle extends KotlinBase {}
@RestController
class FromKotlin extends Middle implements KotlinPaths {
    @GetMapping(BASE) void a() {}
    @GetMapping(ITEMS) void b() {}
    @GetMapping(ROOT) void c() {}
}
@RestController
class FromNone { @GetMapping(BASE) void a() {} }
"#,
    ),
    (
        "src/main/kotlin/com/qa/kt/Heirs.kt",
        r#"package com.qa.kt
import com.qa.base.*
@RestController
@RequestMapping("/kotlin")
class FromJava : JavaBase(), JavaPaths {
    @GetMapping("$BASE/a") fun a() {}
    @GetMapping(ITEMS) fun b() {}
    @GetMapping(HIDDEN) fun c() {}
}
@RestController
class FromKotlin : KotlinPaths, KotlinBase {
    constructor() : super()
    @GetMapping(BASE) fun a() {}
}
@RestController
class Implementing : KotlinPaths { @GetMapping(ITEMS) fun a() {} }
@RestController
class FromNone { @GetMapping(BASE) fun a() {} }
"#,
    ),
];

/// Issue #283: a type has the constants of those of other files it inherits
/// from, before those its file and its package give it: what `javac` and
/// `kotlinc` give each handler. A private one is not inherited, nor does a
/// Kotlin class have those of an interface.
#[test]
fn test_constants_inherited_from_another_file() {
    let root = tempfile::tempdir().unwrap();
    write_files(root.path(), &HEIRS);
    let all = HEIRS.map(|(path, _)| path);
    for parse in [&all[..], &all[5..]] {
        assert_eq!(
            routes_in(root.path(), parse),
            [
                "com.qa.kt.FromJava.a[GET /kotlin/java-base/a]",
                "com.qa.kt.FromJava.b[GET /kotlin/package-items]",
                "com.qa.kt.FromJava.c[GET /kotlin/package-hidden]",
                "com.qa.kt.FromKotlin.a[GET /kotlin-base]",
                "com.qa.kt.FromNone.a[GET /package]",
                "com.qa.kt.Implementing.a[GET /package-items]",
                "com.qa.web.FromJava.Inner.a[GET /java-items]",
                "com.qa.web.FromJava.a[GET /java/java-base]",
                "com.qa.web.FromJava.b[GET /java/java-items]",
                "com.qa.web.FromJava.c[GET /java/other-hidden]",
                "com.qa.web.FromJava.d[GET /java/java-base/all]",
                "com.qa.web.FromKotlin.a[GET /kotlin-base]",
                "com.qa.web.FromKotlin.b[GET /kotlin-items]",
                "com.qa.web.FromKotlin.c[GET /kotlin-root]",
                "com.qa.web.FromNone.a[GET /other]",
            ],
            "parsing {parse:?}"
        );
    }
}

/// What is built from a constant of another file is told by it. What is not a
/// constant stays unknown.
#[test]
fn test_constants_built_from_those_of_another_file() {
    let members = r#"
    static final String SETTING = "${api.base}/set";
    static final String READ = System.getenv("ROOT") + "/read";
    static final String FROM_READ = READ + "/from";
    static final String STATIC = IMPORTED + "/static";
    static final String TWICE = Api.BASE + "/first";
    static final class Other { static final String TWICE = Api.BASE + "/second"; }
    @GetMapping(SETTING) void a() {}
    @GetMapping(READ) void b() {}
    @GetMapping(FROM_READ) void c() {}
    @GetMapping(STATIC) void d() {}
    @GetMapping(TWICE) void e() {}
    @GetMapping(Other.TWICE) void f() {}
"#;
    assert_eq!(
        routes_of("java", "", members),
        [
            "GET /<api.base>/set",
            "GET /<READ>",
            "GET /<FROM_READ>",
            "GET /<IMPORTED>/static",
            "GET /<Api.BASE>/first",
            "GET /<Api.BASE>/second",
        ]
    );
}

/// Two files of routes, two of constants they name, and two of the constants
/// these are built from.
const CHAIN: [(&str, &str); 6] = [
    (
        "src/main/java/com/qa/web/Web.java",
        r#"package com.qa.web;
import com.qa.paths.*;
import static com.qa.paths.Paths.STATIC;
@RestController
@RequestMapping(Paths.ITEMS)
class ItemController {
    @GetMapping(Paths.BARE) void a() {}
    @GetMapping(com.qa.paths.Paths.ITEMS + "/full") void b() {}
    @GetMapping(STATIC) void c() {}
    @GetMapping(Paths.API) void d() {}
    @GetMapping(Paths.Items.ALL) void e() {}
    @GetMapping(Paths.SETTING) void f() {}
    @GetMapping(Paths.LIBRARY) void g() {}
    @GetMapping(Paths.READ) void h() {}
    @GetMapping(Paths.HIDDEN) void i() {}
    @GetMapping(Routes.DEEP) void j() {}
    @GetMapping(RoutesKt.TOP) void k() {}
    @GetMapping(Paths.Nested.OUTER) void l() {}
}
@RestController
class HeirController extends Paths {
    @GetMapping(API) void a() {}
    @GetMapping(ITEMS) void b() {}
    @GetMapping(Items.ALL) void c() {}
    @RestController
    static class Inner { @GetMapping(Items.ALL + "/inner") void a() {} }
}
/** Not those the other files name. */
class Base { static final String API = "/wrong"; }
class Items { static final String NONE = "/wrong"; }
"#,
    ),
    (
        "src/main/kotlin/com/qa/web/Web.kt",
        r#"package com.qa.web
import com.qa.base.Root
import com.qa.paths.Paths
import com.qa.paths.Routes
import com.qa.paths.TOP
@RestController
@RequestMapping(Paths.ITEMS)
class KotlinController : KotlinBase() {
    @GetMapping("${Routes.DEEP}/a") fun a() {}
    @GetMapping(TOP) fun b() {}
    @GetMapping(OWN) fun c() {}
}
open class KotlinBase { companion object { const val OWN = Paths.API + "/own" } }
@RestController
class KotlinHeir : Root() { @GetMapping(Items.ALL) fun a() {} }
"#,
    ),
    (
        "src/main/java/com/qa/paths/Paths.java",
        r#"package com.qa.paths;
import com.acme.Library;
import com.qa.base.Base;
import static com.qa.base.Base.HOST;
public class Paths extends Base {
    private static final String V1 = "/v1";
    public static final String ITEMS = Base.API + V1;
    public static final String BARE = API + "/bare";
    public static final String STATIC = ITEMS + "/static";
    public static final String SETTING = "${api.base}" + API;
    public static final String LIBRARY = Library.ROOT + Base.API;
    public static final String READ = Base.READ + "/read";
    public static final String URL = HOST + V1;
    public static final String ITEMS_URL = URL + Base.API + "/{id}";
    public static final String SETTING_URL = "${items.url}";
    public static class Nested { public static final String OUTER = API + "/outer"; }
}
"#,
    ),
    (
        "src/main/kotlin/com/qa/paths/Routes.kt",
        r#"package com.qa.paths
import com.qa.base.Base.API
import com.qa.base.ROOT as START
const val TOP = "$START/top"
object Routes { const val DEEP = "$API${Paths.ITEMS}$TOP" }
"#,
    ),
    (
        "src/main/java/com/qa/base/Base.java",
        r#"package com.qa.base;
public class Base {
    public static final String API = "/api";
    public static final String HOST = "http://items-host";
    public static final String READ = System.getenv("ROOT");
    private static final String HIDDEN = "/hidden";
    public interface Items { String ALL = API + "/all"; }
}
"#,
    ),
    (
        "src/main/kotlin/com/qa/base/Root.kt",
        r#"package com.qa.base
const val ROOT = "/root"
open class Root { object Items { const val ALL = "$ROOT/all" } }
"#,
    ),
];

/// Issue #286: a constant of another file may be built from those of a third
/// one, and a type have constants and types from one of it. They are the ones
/// the file declaring the constant names, not those of the route. What no file
/// tells is left as it is written there, and the route depends on every file.
#[test]
fn test_constants_built_from_those_of_a_third_file() {
    let root = tempfile::tempdir().unwrap();
    write_files(root.path(), &CHAIN);
    let all = CHAIN.map(|(path, _)| path);
    for parse in [&all[..], &all[..2], &all[..4]] {
        assert_eq!(
            routes_in(root.path(), parse),
            [
                "com.qa.web.HeirController.Inner.a[GET /api/all/inner]",
                "com.qa.web.HeirController.a[GET /api]",
                "com.qa.web.HeirController.b[GET /api/v1]",
                "com.qa.web.HeirController.c[GET /api/all]",
                "com.qa.web.ItemController.a[GET /api/v1/api/bare]",
                "com.qa.web.ItemController.b[GET /api/v1/api/v1/full]",
                "com.qa.web.ItemController.c[GET /api/v1/api/v1/static]",
                "com.qa.web.ItemController.d[GET /api/v1/api]",
                "com.qa.web.ItemController.e[GET /api/v1/api/all]",
                "com.qa.web.ItemController.f[GET /api/v1/<api.base>/api]",
                "com.qa.web.ItemController.g[GET /api/v1/<Library.ROOT>/api]",
                "com.qa.web.ItemController.h[GET /api/v1/<Base.READ>/read]",
                "com.qa.web.ItemController.i[GET /api/v1/<Paths.HIDDEN>]",
                "com.qa.web.ItemController.j[GET /api/v1/api/api/v1/root/top]",
                "com.qa.web.ItemController.k[GET /api/v1/root/top]",
                "com.qa.web.ItemController.l[GET /api/v1/api/outer]",
                "com.qa.web.KotlinController.a[GET /api/v1/api/api/v1/root/top/a]",
                "com.qa.web.KotlinController.b[GET /api/v1/root/top]",
                "com.qa.web.KotlinController.c[GET /api/v1/api/own]",
                "com.qa.web.KotlinHeir.a[GET /root/all]",
            ],
            "parsing {parse:?}"
        );
        let (_, dependencies) = parse_in(root.path(), parse);
        for file in &all[2..] {
            assert!(
                dependencies[all[0]].contains(*file),
                "{file}, parsing {parse:?}"
            );
        }
        let library = "jvm-package:com.acme#Library";
        assert!(dependencies[all[0]].contains(library), "parsing {parse:?}");
    }
}

/// The clients follow the same constants: into the host and the path of a URL,
/// and to the configuration an attribute reads its own from.
#[test]
fn test_client_constants_built_from_those_of_a_third_file() {
    let clients = [
        (
            "src/main/java/com/qa/cli/Clients.java",
            r#"package com.qa.cli;
import com.qa.paths.Paths;
class ItemsRest {
    private RestTemplate rest;
    void a() { rest.getForObject(Paths.ITEMS_URL, String.class); }
    void b() { rest.getForObject(Paths.URL + "/orders", String.class); }
    void c() { rest.getForObject(Paths.HOST + "/typed", String.class); }
    void d() { rest.getForObject(Paths.URL + Paths.LIBRARY + "/known", String.class); }
}
@FeignClient(name = "items", url = Paths.URL, path = Paths.ITEMS)
interface ItemsFeign {
    @GetMapping("/a") String a();
    @GetMapping(Paths.SETTING) String b();
}
@FeignClient(name = "items", url = Paths.SETTING_URL)
interface SettingFeign { @GetMapping("/a") String a(); }
@HttpExchange(Paths.URL)
interface ItemsExchange { @GetExchange("/a") String a(); }
@HttpExchange(Paths.SETTING_URL)
interface SettingExchange {
    @GetExchange("/a") String a();
    @GetExchange(Paths.SETTING) String b();
}
@HttpExchange(Paths.ITEMS)
interface PathExchange { @GetExchange("/a") String a(); }
"#,
        ),
        (
            "src/main/kotlin/com/qa/cli/Clients.kt",
            r#"package com.qa.cli
import com.qa.paths.Paths
class KotlinRest(private val rest: RestTemplate, builder: WebClient.Builder) {
    private val client = builder.baseUrl(Paths.URL).build()
    fun a() = rest.getForObject("${Paths.URL}/a", String::class.java)
    fun b() = client.get().uri("/b").retrieve()
}
"#,
        ),
    ];
    let root = tempfile::tempdir().unwrap();
    write_files(root.path(), &[&clients[..], &CHAIN[2..]].concat());
    let config = "items.url=http://items-setting/v2\n";
    write_files(
        root.path(),
        &[("src/main/resources/application.properties", config)],
    );
    let clients = clients.map(|(path, _)| path);
    let all: Vec<&str> = CHAIN[2..].iter().map(|(path, _)| *path).collect();
    for parse in [[&clients[..], &all].concat(), clients.to_vec()] {
        assert_eq!(
            client_calls_in(root.path(), &parse),
            [
                "com.qa.cli.ItemsExchange.a GET /v1/a] service: items-host",
                "com.qa.cli.ItemsFeign.a GET /v1/api/v1/a] service: items | items-host",
                "com.qa.cli.ItemsFeign.b GET /v1/api/v1/<api.base>/api] service: items | items-host",
                "com.qa.cli.ItemsRest.a GET /v1/api/{id}] service: items-host",
                "com.qa.cli.ItemsRest.b GET /v1/orders] service: items-host",
                "com.qa.cli.ItemsRest.c GET /typed] service: items-host",
                "com.qa.cli.ItemsRest.d GET /<expression>/api/known] service: items-host",
                "com.qa.cli.KotlinRest.a GET /v1/a] service: items-host",
                "com.qa.cli.KotlinRest.b GET /v1/b] service: items-host",
                "com.qa.cli.PathExchange.a GET /api/v1/a] ",
                "com.qa.cli.SettingExchange.a GET /v2/a] service: items-setting",
                "com.qa.cli.SettingExchange.b GET /v2/<api.base>/api] service: items-setting",
                "com.qa.cli.SettingFeign.a GET /v2/a] service: items | items-setting",
            ],
            "parsing {parse:?}"
        );
    }
}

/// The paths of the routes `C<n>.X`, for each `n` of `named`. Each value of
/// `constants` is that of the constant `X` of a class in a file of its own,
/// `C0` being the first.
fn chained_paths(constants: &[String], named: &[usize]) -> Vec<String> {
    let root = tempfile::tempdir().unwrap();
    let mut classes = vec!["Web.java".to_string()];
    let routes = named.iter().enumerate();
    let routes = routes.map(|(i, class)| format!("@GetMapping(C{class}.X) void h{i}() {{}}\n"));
    let web = format!(
        "@RestController class Web {{\n{}}}\n",
        routes.collect::<String>()
    );
    write_files(root.path(), &[(&classes[0], &web)]);
    for (i, value) in constants.iter().enumerate() {
        let source = format!("class C{i} {{ static final String X = {value}; }}\n");
        classes.push(format!("C{i}.java"));
        write_files(root.path(), &[(&classes[i + 1], &source)]);
    }
    let classes: Vec<&str> = classes.iter().map(String::as_str).collect();
    let routes = routes_in(root.path(), &classes);
    assert_eq!(routes, routes_in(root.path(), &classes[..1]));
    let paths = routes.iter().filter_map(|route| route.split_once("[GET "));
    paths
        .map(|(_, path)| path.trim_end_matches(']').to_string())
        .collect()
}

/// The routes of each file of `parse`, in the order of the files.
fn routes_by_file(root: &std::path::Path, parse: &[&str]) -> Vec<String> {
    let entities = parse_entities_in(root, parse).0.into_iter();
    let endpoints = entities.filter(|entity| entity.kind == EntityKind::HttpEndpoint);
    let mut routes: Vec<String> = endpoints
        .map(|entity| format!("{} {}", entity.file_path, entity.name))
        .collect();
    routes.sort();
    routes
}

/// The files of a module whose packages, types and constants have the names
/// that those of any other module have.
fn module(name: &str) -> Vec<(String, String)> {
    let java = format!("{name}/src/main/java/com/qa");
    let kotlin = format!("{name}/src/main/kotlin/com/qa");
    let api = r#"package com.qa;
public class Api {
    public static final String ITEMS = "/NAME/items";
    public static class Nested { public static final String ALL = ITEMS + "/all"; }
}
"#;
    let constants = r#"package com.qa
const val TOP = "/NAME/top"
object Shared { const val DEEP = "$TOP/deep" }
"#;
    let java_controller = r#"package com.qa.web;
import com.qa.*;
@RestController
class JavaController extends Api {
    @GetMapping(Api.ITEMS) void a() {}
    @GetMapping(Api.Nested.ALL) void b() {}
    @GetMapping(ConstantsKt.TOP) void c() {}
    @GetMapping(ITEMS + "/inherited") void d() {}
}
"#;
    let kotlin_controller = r#"package com.qa.web
import com.qa.Api
import com.qa.Shared.DEEP
import com.qa.TOP
@RestController
class KotlinController {
    @GetMapping("${Api.ITEMS}/kotlin") fun a() {}
    @GetMapping(TOP) fun b() {}
    @GetMapping(DEEP) fun c() {}
}
"#;
    [
        (format!("{java}/Api.java"), api),
        (format!("{kotlin}/Constants.kt"), constants),
        (format!("{java}/web/JavaController.java"), java_controller),
        (
            format!("{kotlin}/web/KotlinController.kt"),
            kotlin_controller,
        ),
    ]
    .map(|(file, source)| (file, source.replace("NAME", name)))
    .into()
}

/// Issue #287: the modules of a repository may each declare a type or a
/// constant of the same FQN. A route is built from those of its own, whatever
/// files are parsed with it.
#[test]
fn test_a_route_is_built_from_the_constants_of_its_module() {
    let modules = ["billing", "orders", "shop/orders"];
    let files: Vec<(String, String)> = modules.iter().flat_map(|name| module(name)).collect();
    let root = tempfile::tempdir().unwrap();
    let written: Vec<(&str, &str)> = files.iter().map(|(f, s)| (&f[..], &s[..])).collect();
    write_files(root.path(), &written);
    let all: Vec<&str> = written.iter().map(|(file, _)| *file).collect();
    let expected = |file: &str| -> Vec<String> {
        let name = &file[..file.find("/src/").unwrap()];
        let paths: &[&str] = match file.rsplit('/').next().unwrap() {
            "JavaController.java" => &["/items", "/items/all", "/items/inherited", "/top"],
            "KotlinController.kt" => &["/items/kotlin", "/top", "/top/deep"],
            _ => &[],
        };
        let routes = paths.iter().map(|path| format!("{file} GET /{name}{path}"));
        routes.collect()
    };
    let of_module = |at: usize| all[4 * at..4 * (at + 1)].to_vec();
    let constants_of = |at: usize| all[4 * at..4 * at + 2].to_vec();
    let mut batches: Vec<Vec<&str>> = all.iter().map(|file| vec![*file]).collect();
    batches.extend([all.clone(), of_module(1), of_module(2)]);
    // The constants of a module with the routes of another.
    batches.push([constants_of(0), all[6..8].to_vec()].concat());
    batches.push([constants_of(1), all[10..12].to_vec()].concat());
    for batch in batches {
        let mut expected: Vec<String> = batch.iter().flat_map(|file| expected(file)).collect();
        expected.sort();
        let routes = routes_by_file(root.path(), &batch);
        assert_eq!(routes, expected, "parsing {batch:?}");
    }
}

/// Issue #287: what a module does not declare is taken from the nearest one
/// that does, and may be declared nearer later.
#[test]
fn test_a_route_is_built_from_the_constants_of_the_nearest_module() {
    let mut files = module("shop/orders").split_off(2);
    for name in ["billing", "orders", "shop/api", "zoo/api"] {
        files.extend(module(name).into_iter().take(2));
    }
    let root = tempfile::tempdir().unwrap();
    let written: Vec<(&str, &str)> = files.iter().map(|(f, s)| (&f[..], &s[..])).collect();
    write_files(root.path(), &written);
    let all: Vec<&str> = written.iter().map(|(file, _)| *file).collect();
    for batch in [&all[..], &all[..2], &all[..4], &[all[0], all[1], all[6]]] {
        let (names, dependencies) = parse_in(root.path(), batch);
        let expected = [
            "GET /shop/api/items",
            "GET /shop/api/items/all",
            "GET /shop/api/items/inherited",
            "GET /shop/api/items/kotlin",
            "GET /shop/api/top",
            "GET /shop/api/top",
            "GET /shop/api/top/deep",
        ];
        assert_eq!(names, expected, "parsing {batch:?}");
        for controller in &all[..2] {
            let dependencies = &dependencies[*controller];
            for expected in [
                "jvm-package:com.qa#Api",
                "jvm-package:com.qa#TOP",
                "shop/api/src/main/java/com/qa/Api.java",
                "shop/api/src/main/kotlin/com/qa/Constants.kt",
            ] {
                assert!(dependencies.contains(expected), "{dependencies:?}");
            }
            let mut files = dependencies.iter().filter(|file| file.contains('/'));
            assert!(files.all(|file| file.starts_with("shop/api/")));
        }
    }
}

/// Issue #287: what a module declares hides what others do. A name that may
/// come from several packages is that of the module, and a type of the module
/// that does not have a constant is not replaced with that of another one.
#[test]
fn test_what_a_module_declares_hides_what_others_do() {
    let controllers = [
        (
            "app/src/main/kotlin/com/qa/web/Status.kt",
            r#"package com.qa.web
import com.qa.shared.*
@RestController
class Status {
    @GetMapping(TOP) fun top() {}
    @GetMapping(Paths.ITEMS) fun items() {}
    @GetMapping(Paths.LIBRARY) fun library() {}
}
"#,
        ),
        (
            "app/src/main/java/com/qa/web/Items.java",
            r#"package com.qa.web;
import com.qa.shared.*;
import static com.qa.shared.Paths.*;
import static com.qa.shared.Routes.*;
@RestController
class Items {
    @GetMapping(Paths.ITEMS) void items() {}
    @GetMapping(Paths.LIBRARY) void library() {}
    @GetMapping(Nested.ALL) void nested() {}
}
"#,
        ),
    ];
    let files = [
        controllers[0],
        controllers[1],
        (
            "app/src/main/java/com/qa/shared/Paths.java",
            r#"package com.qa.shared;
public class Paths extends com.acme.Library { public static final String ITEMS = "/app/items"; }
"#,
        ),
        (
            "app/src/main/kotlin/com/qa/shared/Top.kt",
            "package com.qa.shared\nconst val TOP = \"/app/top\"\n",
        ),
        (
            "api/src/main/java/com/qa/shared/Paths.java",
            r#"package com.qa.shared;
public class Paths { public static final String LIBRARY = "/api/library"; }
"#,
        ),
        (
            "api/src/main/java/com/qa/shared/Routes.java",
            r#"package com.qa.shared;
public class Routes { public static class Nested { public static final String ALL = "/api/all"; } }
"#,
        ),
        (
            "api/src/main/java/com/qa/web/Paths.java",
            r#"package com.qa.web;
public class Paths { public static final String ITEMS = "/api/items", LIBRARY = "/api/web"; }
"#,
        ),
        (
            "api/src/main/kotlin/com/qa/web/Top.kt",
            "package com.qa.web\nconst val TOP = \"/api/top\"\n",
        ),
    ];
    let all = files.map(|(file, _)| file);
    for parse in [
        &all[..],
        &all[..2],
        &all[..4],
        &[all[0], all[1], all[6], all[7]],
    ] {
        let (names, _) = parse_with_dependencies(&files, parse);
        let expected = [
            "GET /<Paths.LIBRARY>",
            "GET /<Paths.LIBRARY>",
            "GET /api/all",
            "GET /app/items",
            "GET /app/items",
            "GET /app/top",
        ];
        assert_eq!(names, expected, "parsing {parse:?}");
    }
}

/// Issue #288: the `<` of a regular expression is text. It neither leaves the
/// constant without a value nor hides the names of those of other files after
/// it.
#[test]
fn test_constants_holding_regular_expressions() {
    let files = [
        (
            "src/main/java/com/qa/web/Browse.java",
            r#"package com.qa.web;
import com.qa.paths.Paths;
@Path(Browse.URI)
class Browse {
    private static final String SEGMENT = "{noop: (/)?}{path: ((?<=/).*)?}";
    static final String URI = "/browse/{name}" + SEGMENT;
    @GET void own() {}
    @GET @Path(Paths.NUMBER + "/of") void foreign() {}
    @GET @Path("/{id: (?<number>[0-9]+)}/" + Paths.LAST) void literal() {}
}
class Client {
    private RestTemplate rest;
    void a() { rest.getForObject(Paths.HOST + Paths.NUMBER, String.class); }
}
"#,
        ),
        (
            "src/main/kotlin/com/qa/web/Tail.kt",
            r#"package com.qa.web
import com.qa.paths.Paths
const val number = "no group"
const val TAIL = "{tail: (?<number>[^<>]+)(?<!/)}"
@Path("/tail/" + TAIL + Paths.FILE)
class Tail { @GET fun get() {} }
"#,
        ),
        (
            "src/main/java/com/qa/paths/Paths.java",
            r#"package com.qa.paths;
import com.qa.base.Base;
public class Paths {
    public static final String HOST = "http://files";
    public static final String LAST = "last";
    public static final String FILE = "/files/{file: (?<=/)[^<>]*}" + Base.END;
    public static final String NUMBER = "/numbers/{number: (?<number>[0-9]+)}" + FILE;
}
"#,
        ),
        (
            "src/main/java/com/qa/base/Base.java",
            r#"package com.qa.base;
public class Base { public static final String END = "/end"; }
"#,
        ),
    ];
    let all = files.map(|(file, _)| file);
    let root = tempfile::tempdir().unwrap();
    write_files(root.path(), &files);
    for parse in [&all[..], &all[..2]] {
        let (names, dependencies) = parse_in(root.path(), parse);
        let expected = [
            "GET /browse/{name}{noop}{path}",
            "GET /browse/{name}{noop}{path}/numbers/{number}/files/{file}/end/of",
            "GET /browse/{name}{noop}{path}/{id}/last",
            "GET /tail/{tail}/files/{file}/end",
        ];
        assert_eq!(names, expected, "parsing {parse:?}");
        // A group is not the constant of its name.
        let paths = "jvm-package:com.qa.paths#Paths";
        assert_eq!(
            dependencies[all[1]],
            dependency_set(&[paths, all[2], all[3]])
        );
        assert_eq!(
            client_calls_in(root.path(), parse),
            ["com.qa.web.Client.a GET /numbers/{number}/files/{file}/end] service: files"]
        );
    }
}

/// Issue #294: a pattern may hold what looks like the name of a constant, for
/// which another file has a value. It is text, in the constants of the file, of
/// another one and of a third one, whatever names they are built from too.
#[test]
fn test_patterns_name_no_constant() {
    let files = [
        (
            "src/main/java/com/qa/Rest.java",
            r#"package com.qa;
@Path("/j")
class Rest {
    private static final String OWN = "/{own: [<Canary.A>]+}" + Canary.B;
    private RestTemplate rest;
    @GET @Path(P.ID) void a() {}
    @GET @Path(P.BUILT) void b() {}
    @GET @Path(OWN) void c() {}
    void d() { rest.getForObject(P.HOST + P.BUILT, String.class); }
    void e() { rest.getForObject(P.HOST + OWN, String.class); }
}
"#,
        ),
        (
            "src/main/kotlin/com/qa/KotlinRest.kt",
            r#"package com.qa
@Path("/k")
class KotlinRest { @GET @Path("${P.ID}$TOP") fun a() {} }
"#,
        ),
        (
            "src/main/java/com/qa/P.java",
            r#"package com.qa;
final class P {
    static final String HOST = "http://of";
    static final String ID = "/{sel: [<Canary.A>]+}/of";
    static final String BUILT = ID + Canary.B + Third.ID;
}
"#,
        ),
        (
            "src/main/java/com/qa/Third.java",
            r#"package com.qa;
final class Third { static final String ID = "/{third: [<Canary.A>]+}" + Canary.B; }
"#,
        ),
        (
            "src/main/kotlin/com/qa/Top.kt",
            r#"package com.qa
const val TOP = "/{top: [<Canary.A>]+}${Canary.B}"
"#,
        ),
        (
            "src/main/java/com/qa/Canary.java",
            r#"package com.qa;
final class Canary {
    static final String A = "}/leak";
    static final String B = "/b";
}
"#,
        ),
    ];
    let all = files.map(|(file, _)| file);
    let root = tempfile::tempdir().unwrap();
    write_files(root.path(), &files);
    for parse in [&all[..], &all[..2]] {
        let expected = [
            "GET /j/{own}/b",
            "GET /j/{sel}/of",
            "GET /j/{sel}/of/b/{third}/b",
            "GET /k/{sel}/of/{top}/b",
        ];
        let (names, _) = parse_in(root.path(), parse);
        assert_eq!(names, expected, "parsing {parse:?}");
        assert_eq!(
            client_calls_in(root.path(), parse),
            [
                "com.qa.Rest.d GET /{sel}/of/b/{third}/b] service: of",
                "com.qa.Rest.e GET /{own}/b] service: of",
            ],
            "parsing {parse:?}"
        );
    }
}

/// A constant built from itself, which no compiler accepts, and one built from
/// two times the one before, soon too long, take no longer to read.
#[test]
fn test_chains_of_constants_end() {
    let chain = |next: fn(usize) -> String| -> Vec<String> {
        let first = r#""/c""#.to_string();
        std::iter::once(first).chain((0..64).map(next)).collect()
    };
    let line = chain(|i| format!(r#"C{i}.X + "/{i}""#));
    let whole: String = (0..64).map(|i| format!("/{i}")).collect();
    assert_eq!(
        chained_paths(&line, &[64, 2]),
        [format!("/c{whole}"), "/c/0/1".to_string()]
    );

    let doubled = chain(|i| format!("C{i}.X + C{i}.X"));
    let paths = chained_paths(&doubled, &[1, 15, 64]);
    assert_eq!(paths[..2], ["/c/c", "/<C15.X>"]);
    assert!(paths[2].len() <= 65_535, "{}", paths[2]);

    let circle = [r#""/a" + C1.X"#, r#""/b" + C0.X"#].map(str::to_string);
    assert_eq!(chained_paths(&circle, &[0]), ["/a/b/a<C1.X>"]);
}

/// Each constant is twice the one before.
#[test]
fn test_constants_longer_than_a_class_file_holds_are_unknown() {
    let doubled = |i: usize| format!("static final String A{} = A{i} + A{i};\n", i + 1);
    let doubled: String = (0..64).map(doubled).collect();
    let members = format!(
        r#"static final String A0 = "/a";
{doubled}
@GetMapping(A1) void a() {{}}
@GetMapping(A64) void b() {{}}
"#
    );
    assert_eq!(routes_of("java", "", &members), ["GET /a/a", "GET /<A64>"]);
}

const FOREIGN_CLIENTS: &[(&str, &str)] = &[
    (
        "src/main/java/com/qa/ItemsRest.java",
        r#"package com.qa;
class Hosts { static final String ROOT = "http://root-host"; }
public class ItemsRest extends Hosts {
    private static final String HOST = "http://own-host";
    private static final String ITEMS = Api.HOST + "/items";
    static final String url = "http://wrong-host";
    private RestTemplate rest;
    void a() { rest.getForObject(Api.HOST + "/a", String.class); }
    void b() { rest.getForObject(com.qa.Api.HOST + "/b", String.class); }
    void c() { rest.getForObject(ITEMS + "/c", String.class); }
    void d() { rest.getForObject(HOST + "/d", String.class); }
    void e() { rest.getForObject(this.HOST + "/e", String.class); }
    void f() { rest.getForObject(super.ROOT + "/f", String.class); }
    void g() { rest.getForObject(ItemsRest.this.HOST + "/g", String.class); }
    void h(Settings settings) { rest.getForObject(settings.url + "/h", String.class); }
}
"#,
    ),
    (
        "src/main/java/com/qa/ItemsFeign.java",
        r#"package com.qa;
@FeignClient(name = Api.SERVICE, path = Api.BASE)
public interface ItemsFeign {
    String SERVICE = "own-service";
    String BASE = "/own";
    @GetMapping(Api.ITEMS) String a();
}
"#,
    ),
    (
        "src/main/java/com/qa/ItemsExchange.java",
        r#"package com.qa;
@HttpExchange(Api.HOST)
public interface ItemsExchange {
    String HOST = "http://own-host";
    @GetExchange("/a") String a();
}
"#,
    ),
    (
        "src/main/kotlin/com/qa/KotlinRest.kt",
        r#"package com.qa
class KotlinRest(private val rest: RestTemplate, builder: WebClient.Builder) {
    private val client = builder.baseUrl(BASE).build()
    fun a() = rest.getForObject("${Api.HOST}/a", String::class.java)
    fun b() = rest.getForObject("${Companion.HOST}/b", String::class.java)
    fun c() = client.get().uri("/c").retrieve()
    companion object {
        private const val HOST = "http://own-host"
        private const val BASE = Api.HOST + "/base"
    }
}
"#,
    ),
];

/// Each call the clients of the files of `root` listed in `parse` make, with
/// the services it is sent to.
fn client_calls_in(root: &std::path::Path, parse: &[&str]) -> Vec<String> {
    let (entities, _) = parse_entities_in(root, parse);
    let mut calls: Vec<String> = entities
        .iter()
        .filter(|e| e.kind == EntityKind::HttpClientCall)
        .map(|e| {
            let service = e.signature.as_deref().unwrap_or_default();
            format!("{} {service}", e.fqn.replace("[client", ""))
        })
        .collect();
    calls.sort();
    calls
}

/// Issue #279: the clients name constants by the same rules.
#[test]
fn test_client_constants_named_by_a_type_of_another_file() {
    let root = tempfile::tempdir().unwrap();
    write_files(root.path(), &[FOREIGN_API]);
    write_files(root.path(), FOREIGN_CLIENTS);
    let clients: Vec<&str> = FOREIGN_CLIENTS.iter().map(|(path, _)| *path).collect();
    let all = [&clients[..], &[FOREIGN_API.0]].concat();
    for parse in [all, clients] {
        assert_eq!(
            client_calls_in(root.path(), &parse),
            [
                "com.qa.ItemsExchange.a GET /v1/a] service: items-host",
                "com.qa.ItemsFeign.a GET /api/api-items] service: items-service",
                "com.qa.ItemsRest.a GET /v1/a] service: items-host",
                "com.qa.ItemsRest.b GET /v1/b] service: items-host",
                "com.qa.ItemsRest.c GET /v1/items/c] service: items-host",
                "com.qa.ItemsRest.d GET /d] service: own-host",
                "com.qa.ItemsRest.e GET /e] service: own-host",
                "com.qa.ItemsRest.f GET /f] service: root-host",
                "com.qa.ItemsRest.g GET /g] service: own-host",
                "com.qa.ItemsRest.h GET /h] ",
                "com.qa.KotlinRest.a GET /v1/a] service: items-host",
                "com.qa.KotlinRest.b GET /b] service: own-host",
                "com.qa.KotlinRest.c GET /v1/base/c] service: items-host",
            ],
            "parsing {parse:?}"
        );
    }
}

const SCOPED_CLIENTS: [(&str, &str); 3] = [
    (
        "src/main/resources/application.yml",
        "items:\n  url: http://items-url\norders:\n  url: http://orders-url\n",
    ),
    (
        "src/main/java/com/qa/Clients.java",
        r#"package com.qa;
/* ¿Cuál es el anfitrión de cada cliente? El suyo… */
class Hosts {
    static final String HOST = "http://parent-host";
    RestTemplate rest;
}
class ItemsClient extends Hosts {
    private static final String HOST = "http://items-host";
    void a() { rest.getForObject(HOST + "/a", String.class); }
    void b() { rest.getForObject(this.HOST + "/b", String.class); }
    void c() { rest.getForObject(super.HOST + "/c", String.class); }
    class Inner extends Hosts {
        static final String HOST = "http://inner-host";
        void d() { rest.getForObject(HOST + "/d", String.class); }
        void e() { rest.getForObject(ItemsClient.this.HOST + "/e", String.class); }
    }
}
class OrdersClient extends Hosts {
    void f() { rest.getForObject(HOST + "/f", String.class); }
}
class ItemsByUrl {
    @Value("${items.url}") private String url;
    private RestTemplate rest;
    void g() { rest.getForObject(url + "/g", String.class); }
}
class OrdersByUrl {
    private final String url;
    private RestTemplate rest;
    OrdersByUrl(@Value("${orders.url}") String url) { this.url = url; }
    void h() { rest.getForObject(url + "/h", String.class); }
}
class OtherByUrl {
    private String url;
    private RestTemplate rest;
    void i() { rest.getForObject(url + "/i", String.class); }
}
class SeveralByUrl {
    private RestTemplate rest;
    void j(@Value("${items.url}") String url) { rest.getForObject(url + "/j", String.class); }
    void k(@Value("${orders.url}") String url) { rest.getForObject(url + "/k", String.class); }
}
@FeignClient(name = ItemsFeign.SERVICE)
interface ItemsFeign {
    String SERVICE = "items-service";
    String BASE = "/items";
    @GetMapping(BASE) String l();
}
@FeignClient(name = OrdersFeign.SERVICE)
interface OrdersFeign {
    String SERVICE = "orders-service";
    String BASE = "/orders";
    @GetMapping(BASE) String m();
}
"#,
    ),
    (
        "src/main/kotlin/com/qa/kt/Clients.kt",
        r#"package com.qa.kt
class ItemsClient(private val rest: RestTemplate, @Value("\${items.url}") private val url: String) {
    fun a() = rest.getForObject("$url/a", String::class.java)
    fun b() = rest.getForObject("$HOST/b", String::class.java)
    companion object { private const val HOST = "http://items-host" }
}
class OrdersClient(private val rest: RestTemplate, @Value("\${orders.url}") private val url: String) {
    fun c() = rest.getForObject("$url/c", String::class.java)
    fun d() = rest.getForObject("$HOST/d", String::class.java)
    companion object { private const val HOST = "http://orders-host" }
}
"#,
    ),
];

/// Issue #283: so do the clients of one file, each with constants and
/// `@Value`s of its own. Which `@Value` is meant is not told when a class
/// gives one name to several.
#[test]
fn test_client_constants_are_named_from_where_they_are_written() {
    let root = tempfile::tempdir().unwrap();
    write_files(root.path(), &SCOPED_CLIENTS);
    let clients = [SCOPED_CLIENTS[1].0, SCOPED_CLIENTS[2].0];
    assert_eq!(
        client_calls_in(root.path(), &clients),
        [
            "com.qa.ItemsByUrl.g GET /g] service: items-url",
            "com.qa.ItemsClient.Inner.d GET /d] service: inner-host",
            "com.qa.ItemsClient.Inner.e GET /e] service: items-host",
            "com.qa.ItemsClient.a GET /a] service: items-host",
            "com.qa.ItemsClient.b GET /b] service: items-host",
            "com.qa.ItemsClient.c GET /c] service: parent-host",
            "com.qa.ItemsFeign.l GET /items] service: items-service",
            "com.qa.OrdersByUrl.h GET /h] service: orders-url",
            "com.qa.OrdersClient.f GET /f] service: parent-host",
            "com.qa.OrdersFeign.m GET /orders] service: orders-service",
            "com.qa.OtherByUrl.i GET /i] ",
            "com.qa.SeveralByUrl.j GET /j] ",
            "com.qa.SeveralByUrl.k GET /k] ",
            "com.qa.kt.ItemsClient.a GET /a] service: items-url",
            "com.qa.kt.ItemsClient.b GET /b] service: items-host",
            "com.qa.kt.OrdersClient.c GET /c] service: orders-url",
            "com.qa.kt.OrdersClient.d GET /d] service: orders-host",
        ]
    );
}

const HEIR_CLIENTS: [(&str, &str); 3] = [
    (
        "src/main/java/com/qa/base/BaseClient.java",
        r#"package com.qa.base;
public abstract class BaseClient {
    protected static final String HOST = "http://base-host/v1";
    protected RestTemplate rest;
}
"#,
    ),
    (
        "src/main/java/com/qa/cli/Clients.java",
        r#"package com.qa.cli;
import com.qa.base.BaseClient;
class ItemsClient extends BaseClient {
    void a() { rest.getForObject(HOST + "/a", String.class); }
}
class OtherClient {
    private static final String HOST = "http://other-host";
    private RestTemplate rest;
    void b() { rest.getForObject(HOST + "/b", String.class); }
}
"#,
    ),
    (
        "src/main/kotlin/com/qa/kt/Clients.kt",
        r#"package com.qa.kt
import com.qa.base.BaseClient
private const val HOST = "http://file-host"
class ItemsClient : BaseClient() {
    fun c() = rest.getForObject("$ITEMS_HOST/c", String::class.java)
    companion object { private const val ITEMS_HOST = "${BaseClient.HOST}/items" }
}
class OtherClient(private val rest: RestTemplate) {
    fun d() = rest.getForObject("$HOST/d", String::class.java)
}
"#,
    ),
];

/// Issue #283: a client has the constants of a class of another file too.
#[test]
fn test_client_constants_inherited_from_another_file() {
    let root = tempfile::tempdir().unwrap();
    write_files(root.path(), &HEIR_CLIENTS);
    let all = HEIR_CLIENTS.map(|(path, _)| path);
    for parse in [&all[..], &all[1..]] {
        assert_eq!(
            client_calls_in(root.path(), parse),
            [
                "com.qa.cli.ItemsClient.a GET /v1/a] service: base-host",
                "com.qa.cli.OtherClient.b GET /b] service: other-host",
                "com.qa.kt.ItemsClient.c GET /v1/items/c] service: base-host",
                "com.qa.kt.OtherClient.d GET /d] service: file-host",
            ],
            "parsing {parse:?}"
        );
    }
}

const CLIENT_PATHS: &str = "src/main/java/com/qa/api/ApiPaths.java";
const CLIENT_FEIGN: &str = "src/main/java/com/qa/cli/ItemsFeign.java";
const CLIENT_EXCHANGE: &str = "src/main/java/com/qa/cli/ItemsExchange.java";
const CLIENT_REST: &str = "src/main/java/com/qa/cli/ItemsRest.java";
const CLIENT_TOP_LEVEL: &str = "src/main/kotlin/com/qa/cli/Routes.kt";
const CLIENT_KOTLIN: &str = "src/main/kotlin/com/qa/cli/ItemsClient.kt";

const CLIENT_FILES: &[(&str, &str)] = &[
    (
        CLIENT_PATHS,
        r#"package com.qa.api;
public final class ApiPaths {
    public static final String SERVICE = "items-service";
    public static final String HOST = "http://items-host/v1";
    public static final String BASE = "/api";
    public static final String ITEMS = "/items";
}
"#,
    ),
    (
        CLIENT_FEIGN,
        r#"package com.qa.cli;
import com.qa.api.ApiPaths;
@FeignClient(name = ApiPaths.SERVICE, path = ApiPaths.BASE)
public interface ItemsFeign {
    @GetMapping(ApiPaths.ITEMS + "/{id}")
    String read(long id);
}
"#,
    ),
    (
        CLIENT_EXCHANGE,
        r#"package com.qa.cli;
import com.qa.api.ApiPaths;
@HttpExchange(ApiPaths.HOST)
public interface ItemsExchange {
    @GetExchange("/exchanged")
    String read();
}
"#,
    ),
    (
        CLIENT_REST,
        r#"package com.qa.cli;
import com.qa.api.ApiPaths;
import static com.qa.api.ApiPaths.ITEMS;
public class ItemsRest {
    private RestTemplate restTemplate;
    void export() { restTemplate.getForObject(ApiPaths.HOST + ApiPaths.ITEMS + "/export", String.class); }
    void one(long id) { restTemplate.getForObject("http://h" + ITEMS + "/" + id, String.class); }
    void partly() { restTemplate.getForObject("http://h/a/" + Missing.PART + "/b", String.class); }
    void nothing() { restTemplate.getForObject("http://h/" + Missing.PART, String.class); }
}
"#,
    ),
    (
        CLIENT_TOP_LEVEL,
        "package com.qa.cli\n\nconst val ORDERS = \"/orders\"\nconst val ROOT = \"http://orders-host\"\n",
    ),
    (
        CLIENT_KOTLIN,
        r#"package com.qa.cli
class ItemsClient(builder: WebClient.Builder) {
    private val client = builder.baseUrl(ROOT).build()
    fun read(id: Long) = client.get().uri("$ORDERS/$id").retrieve()
}
"#,
    ),
];

/// Issue #190: client calls resolve the constants of other files as
/// endpoints do — in paths, attributes and imperative URLs, Java and
/// Kotlin, whether the constants file is parsed in the same batch or only
/// found on disk — and depend on their file. An unresolved constant of an
/// imperative URL stays an unknown part, and a call left without a literal
/// segment is not indexed.
#[test]
fn test_client_calls_resolve_constants_from_other_files() {
    let root = tempfile::tempdir().unwrap();
    write_files(root.path(), CLIENT_FILES);
    let clients = [CLIENT_FEIGN, CLIENT_EXCHANGE, CLIENT_REST, CLIENT_KOTLIN];
    let mut all = clients.to_vec();
    all.extend([CLIENT_PATHS, CLIENT_TOP_LEVEL]);
    for parse in [&all[..], &clients[..]] {
        let (entities, dependencies) = parse_entities_in(root.path(), parse);
        let mut calls: Vec<(String, String, String)> = entities
            .into_iter()
            .filter(|e| e.kind == EntityKind::HttpClientCall)
            .map(|e| {
                assert!(
                    e.fqn.ends_with(&format!("[client {}]", e.name)),
                    "{}",
                    e.fqn
                );
                let method = e.fqn.split('[').next().unwrap_or_default().to_string();
                (method, e.name, e.signature.unwrap_or_default())
            })
            .collect();
        calls.sort();
        let expected = [
            (
                "ItemsClient.read",
                "GET /orders/{id}",
                "service: orders-host",
            ),
            (
                "ItemsExchange.read",
                "GET /v1/exchanged",
                "service: items-host",
            ),
            (
                "ItemsFeign.read",
                "GET /api/items/{id}",
                "service: items-service",
            ),
            (
                "ItemsRest.export",
                "GET /v1/items/export",
                "service: items-host",
            ),
            ("ItemsRest.one", "GET /items/{id}", "service: h"),
            ("ItemsRest.partly", "GET /a/{PART}/b", "service: h"),
        ]
        .map(|(method, name, signature)| {
            (
                format!("com.qa.cli.{method}"),
                name.to_string(),
                signature.to_string(),
            )
        });
        assert_eq!(calls, expected, "parsing {parse:?}");
        for (file, constants) in [
            (CLIENT_FEIGN, CLIENT_PATHS),
            (CLIENT_EXCHANGE, CLIENT_PATHS),
            (CLIENT_REST, CLIENT_PATHS),
            (CLIENT_KOTLIN, CLIENT_TOP_LEVEL),
        ] {
            assert!(
                dependencies[file].contains(constants),
                "{file} must depend on {constants}: {:?}",
                dependencies[file]
            );
        }
    }
}

const DOLLAR_CLIENTS: &str = "src/main/kotlin/com/qa/cli/Clients.kt";

const DOLLAR_FILES: &[(&str, &str)] = &[
    (
        "src/main/resources/application.yml",
        "items:\n  url: http://items-host/v1\n",
    ),
    (
        "src/main/kotlin/com/qa/cli/Names.kt",
        "package com.qa.cli\n\nconst val SERVICE = \"orders-service\"\nconst val ROOT = \"/\\$v2\"\n",
    ),
    (
        DOLLAR_CLIENTS,
        r#"package com.qa.cli

@FeignClient(name = "items", url = "\${items.url}")
interface ItemsFeign {
    @GetMapping("/\$count")
    fun count(): Int
}

@FeignClient(name = "$SERVICE", path = "${ROOT}/orders")
interface OrdersFeign {
    @GetMapping($$"/$all")
    fun all(): String
}

@HttpExchange($$"${items.url}/x")
interface ItemsExchange {
    @GetExchange("/{id}")
    fun read(): String
}
"#,
    ),
];

/// Issue #275: a `$` a Kotlin client escapes is that of a property of the
/// configuration, any other the start of a template, whose constant may be one
/// of another file.
#[test]
fn test_dollars_of_kotlin_clients() {
    let root = tempfile::tempdir().unwrap();
    write_files(root.path(), DOLLAR_FILES);
    let (entities, _) = parse_entities_in(root.path(), &[DOLLAR_CLIENTS]);
    let mut calls: Vec<_> = entities
        .iter()
        .filter(|e| e.kind == EntityKind::HttpClientCall)
        .map(|e| (e.fqn.as_str(), e.signature.as_deref().unwrap_or_default()))
        .collect();
    calls.sort();
    assert_eq!(
        calls,
        [
            (
                "com.qa.cli.ItemsExchange.read[client GET /v1/x/{id}]",
                "service: items-host",
            ),
            (
                "com.qa.cli.ItemsFeign.count[client GET /v1/$count]",
                "service: items | items-host",
            ),
            (
                "com.qa.cli.OrdersFeign.all[client GET /$v2/orders/$all]",
                "service: orders-service",
            ),
        ]
    );
}

const SECRET_PATHS_JAVA: (&str, &str) = (
    "src/main/java/com/qa/ign/ApiPaths.java",
    "package com.qa.ign;\n\npublic final class ApiPaths {\n    public static final String BASE = \"/secret\";\n}\n",
);

const SECRET_ORDERS_JAVA: (&str, &str) = (
    "src/main/java/com/qa/ign/web/OrderController.java",
    "package com.qa.ign.web;\n\nimport com.qa.ign.ApiPaths;\n\n@RestController\n@RequestMapping(ApiPaths.BASE)\npublic class OrderController {\n    @GetMapping(\"/x\")\n    public String read() { return \"\"; }\n}\n",
);

const SECRET_ROUTES_KT: (&str, &str) = (
    "src/main/kotlin/com/qa/ign/Routes.kt",
    "package com.qa.ign\n\nconst val VERSION = \"secret-v\"\n",
);

const SECRET_STATUS_KT: (&str, &str) = (
    "src/main/kotlin/com/qa/ign/StatusController.kt",
    "package com.qa.ign\n\n@RestController\nclass StatusController {\n    @GetMapping(\"/k/$VERSION\")\n    fun status(): String = \"\"\n}\n",
);

/// Issue #85: a gitignored constants file is never read, whether found by
/// the JVM layout or in the package directory, though discovery skipping
/// it means only the controller is parsed: its routes keep their
/// placeholders, as they would if the file did not exist.
#[test]
fn test_route_constants_skip_gitignored_files() {
    let files = [
        (".git/HEAD", "ref: refs/heads/main\n"),
        (".gitignore", "ApiPaths.java\nRoutes.kt\n"),
        SECRET_PATHS_JAVA,
        SECRET_ORDERS_JAVA,
        SECRET_ROUTES_KT,
        SECRET_STATUS_KT,
    ];
    let (names, dependencies) =
        parse_with_dependencies(&files, &[SECRET_ORDERS_JAVA.0, SECRET_STATUS_KT.0]);
    assert_eq!(names, vec!["GET /<ApiPaths.BASE>/x", "GET /k/<VERSION>"]);
    // The file would be read if it were not ignored: a change making it
    // indexable re-parses the controller.
    assert!(dependencies[SECRET_ORDERS_JAVA.0].contains("jvm-package:com.qa.ign#ApiPaths"));
}

/// Issue #86: a constants file linked from outside the repository is never
/// read, nor a package directory linked from outside it.
#[cfg(unix)]
#[test]
fn test_route_constants_skip_symlinks() {
    let outside = tempfile::tempdir().unwrap();
    write_files(
        outside.path(),
        &[
            ("ApiPaths.java", SECRET_PATHS_JAVA.1),
            (
                "shared/Shared.kt",
                "package com.qa.shared\n\nconst val SHARED = \"outside\"\n",
            ),
        ],
    );
    let root = tempfile::tempdir().unwrap();
    let controller = (
        "src/main/kotlin/com/qa/api/SharedController.kt",
        "package com.qa.api\n\nimport com.qa.shared.SHARED\n\n@RestController\nclass SharedController {\n    @GetMapping(\"/k/$SHARED\")\n    fun shared(): String = \"\"\n}\n",
    );
    write_files(root.path(), &[SECRET_ORDERS_JAVA, controller]);
    std::os::unix::fs::symlink(
        outside.path().join("ApiPaths.java"),
        root.path().join(SECRET_PATHS_JAVA.0),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("shared"),
        root.path().join("src/main/kotlin/com/qa/shared"),
    )
    .unwrap();

    let (names, _) = parse_in(root.path(), &[SECRET_ORDERS_JAVA.0, controller.0]);

    assert_eq!(names, vec!["GET /<ApiPaths.BASE>/x", "GET /k/<SHARED>"]);
}

const FLAT_ROUTES_KT: (&str, &str) = (
    "src/main/kotlin/Routes.kt",
    "package com.qa.flat\n\nconst val VERSION = \"v3\"\n\nobject Paths {\n    const val BASE = \"/base\"\n}\n",
);

const FLAT_STATUS_KT: (&str, &str) = (
    "src/main/kotlin/api/StatusController.kt",
    "package com.qa.flat\n\n@RestController\n@RequestMapping(\"/status\")\nclass StatusController {\n    @GetMapping(\"/$VERSION\")\n    fun status(): String = \"\"\n}\n",
);

const FLAT_DETAILS_KT: (&str, &str) = (
    "src/main/kotlin/web/DetailsController.kt",
    "package com.qa.web\n\nimport com.qa.flat.VERSION\nimport com.qa.flat.Paths\n\n@RestController\n@RequestMapping(Paths.BASE)\nclass DetailsController {\n    @GetMapping(\"/$VERSION/details\")\n    fun details(): String = \"\"\n}\n",
);

const FLAT_PATHS_JAVA: (&str, &str) = (
    "src/main/java/ApiPaths.java",
    "package com.qa.flatj;\n\npublic final class ApiPaths {\n    public static final String BASE = \"/flat-java\";\n}\n",
);

const FLAT_ORDERS_JAVA: (&str, &str) = (
    "src/main/java/web/OrderController.java",
    "package com.qa.flatj.web;\n\nimport com.qa.flatj.ApiPaths;\n\n@RestController\n@RequestMapping(ApiPaths.BASE)\npublic class OrderController {\n    @GetMapping(\"/x\")\n    public String read() { return \"\"; }\n}\n",
);

/// Issue #90: in a source tree whose directories do not follow the
/// packages, a constant of a file outside the batch is found among the
/// files declaring its package, as it is when that file is parsed too, and
/// that file is a dependency of the controller.
#[test]
fn test_route_constants_in_files_outside_their_package_directory() {
    let files = [
        FLAT_ROUTES_KT,
        FLAT_STATUS_KT,
        FLAT_DETAILS_KT,
        FLAT_PATHS_JAVA,
        FLAT_ORDERS_JAVA,
    ];
    let expected = vec!["GET /base/v3/details", "GET /flat-java/x", "GET /status/v3"];
    let controllers = [FLAT_STATUS_KT.0, FLAT_DETAILS_KT.0, FLAT_ORDERS_JAVA.0];
    for parse in [&files.map(|(path, _)| path)[..], &controllers[..]] {
        let (names, dependencies) = parse_with_dependencies(&files, parse);
        assert_eq!(names, expected, "parsing {parse:?}");
        for (controller, constants) in [
            (FLAT_STATUS_KT.0, FLAT_ROUTES_KT.0),
            (FLAT_DETAILS_KT.0, FLAT_ROUTES_KT.0),
            (FLAT_ORDERS_JAVA.0, FLAT_PATHS_JAVA.0),
        ] {
            let deps = &dependencies[controller];
            assert!(
                deps.contains(constants),
                "{constants} missing from {deps:?}"
            );
        }
    }
}

/// A renamed endpoint keeps its route and gets the FQN and UUID of its new
/// name.
#[test]
fn test_renamed_endpoint_identity() {
    let entities = extract(
        "java",
        "package com.shop;\n\n@Path(Other.BASE)\npublic class R {\n    @GET\n    public void get() {}\n}\n",
    );
    let endpoint = entities
        .iter()
        .find(|e| e.kind == EntityKind::HttpEndpoint)
        .unwrap();
    assert_eq!(endpoint.name, "GET /<Other.BASE>");
    let renamed = super::rename_endpoint(endpoint, "GET /base");
    assert_eq!(renamed.fqn, "com.shop.R.get[GET /base]");
    assert_ne!(renamed.uuid, endpoint.uuid);
    assert_eq!(
        renamed.docstring.as_deref(),
        Some("HTTP endpoint GET /base, served by R.get.")
    );
    assert!(matches!(
        renamed.reference_intents.as_slice(),
        [ReferenceIntent::RoutesTo { .. }]
    ));
}
