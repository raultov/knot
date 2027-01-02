# knot

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Rust](https://img.shields.io/badge/rust-2024-brightgreen.svg)](https://www.rust-lang.org)
[![knot MCP server](https://glama.ai/mcp/servers/raultov/knot/badges/score.svg)](https://glama.ai/mcp/servers/raultov/knot)

<div align="center">
  <a href="https://glama.ai/mcp/servers/raultov/knot">
    <img src="https://glama.ai/mcp/servers/raultov/knot/badges/card.svg" alt="knot MCP server" />
  </a>
</div>

**knot** is a high-performance codebase indexer that extracts structural and semantic information from source code, enabling AI agents to understand, analyze, and navigate large code repositories. Currently supports Java, Kotlin, TypeScript, JavaScript/Node.js, Rust, Python, **Groovy**, **C/C++**, **Objective-C**, **C#**, HTML, and CSS/SCSS, plus **Build Systems** (Maven pom.xml, Gradle build.gradle and build.gradle.kts, Jenkins pipeline, **Cargo.toml**, **MSBuild .csproj + Directory.Packages.props**), **Configuration Files** (YAML, JSON, .properties — optional), **Kubernetes + Helm** (optional), and **Cross-Repo Dependency Linking** with full cross-language linking.

For recent release notes see [CHANGELOG.md](CHANGELOG.md).

Releases are cut by `cargo-dist` from `.github/workflows/release.yml` on every `vX.Y.Z` tag.
After `announce` publishes the GitHub Release, the hand-written `notify-site` job sends a
`repository_dispatch` (`upstream-release`) to `raultov/knot-site`, which then refreshes the
release feed of <https://www.knot.kz> on its own. It needs the `KNOT_SITE_DISPATCH_TOKEN`
secret: a fine-grained PAT scoped to `raultov/knot-site` with `Contents: Read and write`.
Prereleases are skipped. `allow-dirty = ["ci"]` in `dist-workspace.toml` keeps `dist init`
from overwriting that job.

The indexer automatically builds:
- **Vector Search Database** (Qdrant) — semantic understanding via embeddings
- **Graph Database** (Neo4j) — architectural relationships via call graphs

This dual-database approach powers both:
- **MCP (Model Context Protocol) Server** — Exposes read-only tools (search, callers, explore, list_files, list_endpoints, repos, deps) to any LLM client (Claude, Gemini, ChatGPT, Cursor, etc.)
- **CLI Tool** — Standalone `knot` command for terminal and scripting environments

### Knot in action

<div align="center">

<img src="demo-cli.gif" alt="knot CLI demo" width="80%">

**CLI** — instant reverse dependency lookup

</div>

<div align="center">

<img src="demo-mcp.gif" alt="knot MCP demo" width="80%">

**MCP** — JSON-RPC protocol for AI agents

</div>

---

## 🧮 Token Efficiency — Measured, Not Claimed

An LLM agent exploring an unfamiliar codebase pays for every byte it reads.
Without an index it greps and then reads whole files; with knot it receives a
targeted answer. The difference was measured on **real indexed repositories**
across fourteen realistic tasks, covering six of the seven tools (`files` is
left out; see the caveats below):

| Repo | Lang | Task | knot tokens | Read-the-code tokens | Reduction |
|------|------|------|------------:|---------------------:|----------:|
| spring-ai | Java | discovery — *how does the chat client run the advisor chain?* | 675 | 12 582 | **94.6%** |
| spring-ai | Java | callers — *who uses `ToolCallingManager`?* | 3 877 | 46 324 | **91.6%** |
| spring-ai | Java | explore — *structure of `DefaultChatClient.java`* | 4 226 | 10 206 | **58.6%** |
| puppeteer | TypeScript | discovery — *how is a CDP session created?* | 352 | 4 462 | **92.1%** |
| puppeteer | TypeScript | callers — *who calls `createCDPSession`?* | 704 | 46 060 | **98.5%** |
| puppeteer | TypeScript | explore — *structure of the `Page` API* | 5 558 | 28 856 | **80.7%** |
| knot | Rust | discovery — *how are call intents resolved?* | 747 | 52 577 | **98.6%** |
| knot | Rust | callers — *who calls `format_references_result`?* | 111 | 18 929 | **99.4%** |
| knot | Rust | explore — *structure of the graph query module* | 4 911 | 28 855 | **83.0%** |
| spring-petclinic | Java | endpoints — *every endpoint and its handler* | 725 | 1 277 | **43.2%** |
| spring-petclinic | Java | endpoints — *who serves `GET /owners/42/pets/7/edit`?* | 78 | 1 277 | **93.9%** |
| knot | Rust | deps — *which repositories depend on knot?* | 20 | 2 021 | **99.0%** |
| browser-control-mcp | Rust | deps — *what does it depend on, transitively?* | 33 | 3 065 | **98.9%** |
| (all) | — | repos — *which repositories are indexed, and what is each?* | 303 | 835 | **63.7%** |
| **TOTAL** | — | **14 tasks** | **22 320** | **257 326** | **91.3%** |

**≈ 11.5× fewer tokens** for the fourteen questions — 235 000 tokens saved,
enough to keep a long refactoring session inside a single context window. The
saving comes from the questions that otherwise mean reading code (`discovery`,
`callers`, `explore`: 91.5%, ≈ 12×) and from the cross-repository and route
questions (`deps`, an endpoint lookup: 94–99%); the full endpoint catalogue of
a small application saves 43%. Measured on 2026-12-20 with the knot CLI built
from master (1.31.0 plus the compact `endpoints` answer), against indexes built
by knot-server 0.22.0 (knot 1.29.0): spring-ai, puppeteer and spring-petclinic
indexed from scratch, the other repositories kept up to date by incremental
syncs.

<details>
<summary><b>Methodology (and how to reproduce it)</b></summary>

Both sides are measured on the **exact bytes an LLM would receive as tool
output**, counted with OpenAI's `cl100k_base` tokenizer (tiktoken):

| Task | knot side | Read-the-code side |
|------|-----------|--------------------|
| `discovery` | `knot search "<question>" --repo <r> --output markdown` | `rg -l <keyword>` (candidate list) **+ full read of the files that actually answer the question** |
| `callers` | `knot callers "<symbol>" --repo <r> --output markdown` | `rg -n "\b<symbol>\b"` **+ full read of the first 5 distinct files with hits** |
| `explore` | `knot explore "<file>" --repo <r> --output markdown` | full read of the file |
| `endpoints` | `knot endpoints [--method M] [--path P] --repo <r> --output markdown` | `rg -n -A1` over the Spring MVC / JAX-RS mapping annotations (the line after each one names its handler) |
| `deps` | `knot deps <r> [--reverse] --output markdown` | reverse: `rg -l <name>` over the build manifests of every checkout; forward: `ls -1` of the checkouts; **+ full read of the manifests that declare the dependencies** |
| `repos` | `knot repos --output markdown` | `ls -1 <checkout>` and `rg --files <checkout> \| wc -l` for every checkout |

The baseline is deliberately **generous**, so the measured saving is a lower
bound:

- greps are restricted to the source files of the language (`-t java`, `-t ts`,
  `-t rust`) — no changelogs, no generated docs, no `node_modules` — and run
  from the repository root, so they print paths relative to it;
- for `discovery` the baseline is given *oracle file selection*: it reads only
  the files that answer the question, with zero wasted reads, and so does
  `deps`, which reads only the manifests that declare the dependencies;
- for `callers` it reads at most 5 files, while a rigorous impact analysis would
  need every file with a textual hit;
- `endpoints` reads no file at all: on spring-petclinic the grep alone answers,
  the class-level `@RequestMapping` prefix included;
- the workspace of `deps` and `repos` holds the 14 public checkouts of the 16
  repositories indexed, while knot's `repos` answer lists all 16.

Honest caveats: knot's cost scales with the **number of results**, not with repo
size. `callers` answers list the references made from production code and
**count** those made from test code (`+N in tests`, issue #52). Listing them too
(`include_tests`, CLI `--include-tests`) costs 18 615 / 868 / 1 154 tokens for
the three `callers` rows and brings the total saving to **85.1%**:
`ToolCallingManager` has 444 references, 358 of them in tests, and
`format_references_result` is called mostly by unit tests. The `explore` rows
for large files are the least favourable among the code questions, because
signatures plus docstrings are a large fraction of a well-documented file.

`files` is not in the table because it saves no tokens: a list of files costs
about the same however it is printed, and on three directories (a glob of
spring-ai's chat-client tests, puppeteer's CDP layer, knot's resolver) its
answer cost 14–23% more than `rg --files <dir> | xargs wc -l`. It is a
navigation tool: use it for what a grep cannot give, exactly the files that are
indexed, the scope for `search --path`, and entity counts rather than line
counts. The endpoint catalogue saves 43% on spring-petclinic, whose 17 routes
are literal strings that a grep shows in full. Matching a concrete URL against
the route templates is where the grep stops being enough (93.9%), and a service
whose paths come from constants or other files would need reads that this
baseline does without. `deps` and `repos` answers cost a few tokens per
repository.

How the answers shrank on the same snapshots (knot tokens, 9 tasks): 59 579 with
knot 1.12.4, 53 806 with 1.14.1 (compact search and explore answers, #50) and
28 373 with 1.15.0 (compact callers answers, #52), all on an index built
incrementally that still held the stale entities of #53; 20 266 with 1.15.1
after a `--clean` re-index. The `callers` rows alone went from 29 772 to 4 194
tokens. The clean re-index also changed rows of repositories without stale
entities (re-computed embeddings and edges), by a few hundred tokens. The
2026-12-19 measurement (21 161 tokens) runs on newer snapshots of the three
repositories, which grew (entities: spring-ai +33%, knot +13%, puppeteer +5%):
both sides rose (the
read-the-code side by 13%, knot's answers by 4%), so it is not a like-for-like
comparison with the earlier figures. On 2026-12-20 the greps of the baseline
moved to paths relative to the repository root: absolute paths had added
6 082 tokens to the read-the-code side of those nine tasks (254 933 → 248 851),
while knot's side stayed at 21 161.

Repositories measured (as indexed): `spring-ai` 3 071 files / 37 014 entities
(commit `2d24f3c`), `puppeteer` 1 333 files / 12 354 entities (`8b83d9f`),
`knot` 432 files / 6 731 entities (`1674e3f`), `spring-petclinic` 64 files /
5 278 entities (`3be767b`); the `deps` rows read `knot-lite` (`73204a3`),
`knot-server` (`7f3d76d`), `browser-control-mcp` (`10b3e34`),
`cdp-browser-lite` (`1a3e7b0`) and `bidi-browser-lite` (`d152619`). Raw
measurements are stored in
[`.perf_metrics/token_savings.json`](.perf_metrics/token_savings.json).

```bash
pip install tiktoken            # optional: falls back to a chars/4 estimate
# edit the `root` and `workspace` paths in scripts/token_savings_tasks.json to match your checkouts
python3 scripts/token_savings_benchmark.py \
  --config scripts/token_savings_tasks.json \
  --save-json .perf_metrics/token_savings.json
```

The task definitions live in
[`scripts/token_savings_tasks.json`](scripts/token_savings_tasks.json) and the
harness in
[`scripts/token_savings_benchmark.py`](scripts/token_savings_benchmark.py);
point them at any repository you have indexed to measure your own codebase.

</details>

---

## ✨ Key Features

**🔍 Code Intelligence Tools**
- **`search_hybrid_context`**: Semantic + structural search. Find code by meaning, class name, method signature, docstrings, or comments. Returns full context including dependencies.
- **`find_callers`**: Reverse dependency lookup. Identify dead code, perform impact analysis, or understand the full call chain of any function/method. Whenever the query resolves to more than one entity sharing the same name (e.g., `find_nearest_entity_by_line` in different files), results are automatically grouped by target (`### Target: <fqn> at <file>:<line>`) showing which specific entity each caller references — including when only one of the homonyms has callers, and a header each for the homonyms two repositories hold at the same path and line. A genuinely single-target resolution keeps the concise ungrouped form. Supports cross-repository call resolution via `DEPENDS_ON` graph edges. A call whose receiver type is declared in the caller's own repository never binds to a dependency's same-named type, even when the local member is not indexed (macro-generated, derived, annotation-processed): it stays unresolved instead. A call never binds to a same-named entity of another language either (a Python `len(x)` to a Rust method, `frame.page()` to a Markdown heading), and such a homonym does not hide the target of its own language; Rust calls the C functions an `extern` block declares, C those Rust exports with `#[no_mangle]` or `#[export_name = "x"]`, Python those of PyO3 (`#[pyfunction]`, `#[pymethods]`), and JavaScript those of `#[wasm_bindgen]` and `#[napi]` that keep their name. When no entity of the repositories in scope has the name, it is looked up in the repositories they depend on, and only the references made from the scope are listed, with a note (`knot callers "TokenVerifier.verify" --repo my-app`). Likewise, a call on a type no indexed repository declares (JDK, standard library, third-party package: `String.valueOf(..)`, a field typed `ModelMapper`) never binds to a repository method that merely shares the callee's name. In Java and Kotlin, an unqualified type name — a call receiver, a receiver named after its type (`config` → `Config`), an `extends` or a type reference — resolves through the caller file's imports: a single-type import (or Kotlin `as` alias) first, then the file's own package, then on-demand imports (`com.x.*`), so same-named types of different packages are never mixed up; an import of a type no indexed repository declares leaves the call unresolved. For JVM languages (Java/Kotlin/Groovy) it also surfaces method-level `OVERRIDES` edges bidirectionally — an **Overridden by** group listing subtype implementations/overrides and an **Overrides** group listing the supertype methods a method implements/overrides — plus a **Dispatched calls** group listing callers that reach the queried method through dynamic dispatch (bound to an override or to the supertype method), so an interface method called only through its implementation (or vice versa) is never reported as unused. Between a Kotlin method and a Java or Groovy one, Kotlin and Java names of the same JVM type match when the parameters are compared (`Int`/`int`/`Integer`, `IntArray`/`int[]`, `Array<String>`/`String[]`, `MutableList`/`List`, `Any`/`Object`), so a Java class implementing a Kotlin interface links its overrides. The interface or superclass may be of another repository, a library indexed as a dependency: its callers then list the implementations of the consumers.
- **`explore_file`**: File anatomy inspection. Quickly see all classes, interfaces, methods, functions, constants, and other entities in a file with signatures and documentation. Attribute-usage markup tokens (`html_class`, `html_id`) are summarized in a separate section by default to avoid cluttering code lists; use `--include-markup` (CLI) or `include_markup: true` (MCP) to list them in full. The MCP result is text only (no `structuredContent`), so every client gets the full outline.
- **`list_repo_dependencies`** (MCP) / **`knot deps`** (CLI): Dependency graph visualization. Show which repositories depend on each other, forward and reverse, with transitive resolution.
- **`list_files`** (MCP) / **`knot files`** (CLI): Read-only file enumeration with entity counts, deterministically ordered. Accepts an optional `path` — a repo-relative directory prefix matched on a path boundary (`src/api` never matches `src/api-notes.md`) or a glob (`src/**/*_test.rs`). Prefixes and globs alike page the repository file list in pages of 2000 entries with per-page boundary filtering, ensuring no valid candidates are dropped. When output exceeds 2000 matches, a truncation notice is displayed below the table reporting the exact pre-truncation match count when known (or an explicit lower bound when the scan stopped early). JSON output carries `total_matches` and `total_is_lower_bound`. A single repository is named once above the table instead of on every row; a scope of several repositories keeps the column. Pair with the new `--path`/`path` scope on `search_hybrid_context` to restrict a semantic search to a subtree.
- **`list_endpoints`** (MCP) / **`knot endpoints`** (CLI): HTTP endpoint catalogue. Lists the endpoints Java and Kotlin code serves — JAX-RS (class/method `@Path` + `@GET`/`@POST`/…) and Spring MVC (class `@RequestMapping` + `@GetMapping`/… or `@RequestMapping(method = …)`) — as `<METHOD> <path>` with the handler method each one routes to. Class and method paths are joined, path arrays expand, path-variable patterns are dropped (`{id: [0-9]+}` → `{id}`), those a constant holds included, and string constants resolve whether declared in the same file or in another file of the repository (found through imports and package; Java `import static`, single or on demand, included; Kotlin `const val` templates included, and Kotlin top-level `const val`s of the package or imported ones, which Java names by the class of their file, `RoutesKt.ITEMS`, or the one `@file:JvmName` gives it), also when the directories do not follow the packages (`src/main/kotlin/Routes.kt` in package `com.x`); a gitignored or symlinked file never supplies a constant. A constant is the one the compiler takes. Named by its type (`Api.BASE`, `ApiPaths.Items.ALL` for a nested one), it is that of the type, never one the file declares under the same name; by its name alone (`BASE`), the one the type naming it declares or inherits, from another file too, else that of a type around it, else the imported one, so each controller of a file may have a `BASE` of its own. One built from constants of other files (`ITEMS = Base.API + "/items"`) has their values, whatever file names it. When several modules of the repository declare a type or a constant of the same name, it is the one of the module of the route, else that of the nearest module. A comment in an annotation is no part of it. A `$` stays in the path (`/$metadata`) unless it starts a template, which it does in Kotlin alone (`\$`, `${'$'}` and `$$"…"` are read as Kotlin does), and a property of the configuration (`"${api.base}/x"`) is listed as `<api.base>`. An incremental run re-indexes the files whose routes use a constant of a changed file, or one built from it, so a route follows an edit of a shared constant, and a route whose constant resolved nowhere picks it up once a file of the package declares it, whatever its directory (a Kotlin top-level `const val`, or the constants class of a Java route). Filters: `method` (case-insensitive; `ANY`, a `@RequestMapping` without `method`, matches every method) and `path` (segment-wise prefix where an endpoint's `{variable}` segment matches any value, so a concrete URL such as `/api/owners/42` finds `GET /api/owners/{id}`). Each endpoint is an `http_endpoint` entity linked to its handler by a `ROUTES_TO` edge: `find_callers` on a handler lists it under **HTTP routes** (a handler reached only over HTTP is never reported as unused), `explore_file` groups a resource's endpoints under **HTTP Endpoints**, and `search_hybrid_context` finds them by route. Paths are relative to the application — the context path (`server.servlet.context-path`, `@ApplicationPath`) is not applied to the listed paths. Declarative clients (`@FeignClient`, `@RegisterRestClient`, `@HttpExchange` interfaces) are not endpoints, and interfaces generated at build time (OpenAPI generator) are not in the source tree. An unresolved constant stays visible as `<expression>`.
- **HTTP client linking** (Java/Kotlin, heuristic): every routed method of a declarative client — OpenFeign (`@FeignClient`), MicroProfile REST Client (`@RegisterRestClient`), Spring HTTP interface (`@GetExchange`/`@HttpExchange`) — and every imperative call — `RestTemplate` (`getForObject`, `postForEntity`, `exchange(url, HttpMethod.X, …)`, …), `WebClient` / `RestClient` (`.get().uri(…)`, `.method(HttpMethod.X).uri(…)`) — becomes an `http_client_call` entity (`GET /api/items/{id}`, base URL path applied), and after every indexing run an `HTTP_CALLS` edge links it to the endpoint it hits, across every indexed repository and whatever the indexing order — no build dependency between client and server is needed. Each recomputation is a single transaction serialized across concurrent indexers (cluster nodes sharing Neo4j), so readers never see the edges half replaced and the last run sees every repository. The subgraph query (knot-server's graph API) accepts `HTTP_CALLS`. `find_callers` on a handler or endpoint lists the client calls under **HTTP callers (heuristic: client call → endpoint)**, and `explore_file` groups them under **HTTP Client Calls**. Base URLs come from the annotation (`url`, `path`, `baseUri`) or the client's configuration (`spring.cloud.openfeign.client.config.<name>.url`, `quarkus.rest-client.<key>.url`, `<key>/mp-rest/url`, `${prop:default}` placeholders); the `application*` / `bootstrap*` `.yml|.yaml|.properties` and `microprofile-config.properties` files are read for this even without `--include-config-files` (test sources, gitignored files and symlinks excluded). The Feign service name and the URL host select the servers whose `spring.application.name` / `quarkus.application.name` match; a server's context path (`server.servlet.context-path`, `spring.mvc.servlet.path`, `quarkus.http.root-path`, `@ApplicationPath`, …) may or may not appear in the client path. A server's configuration edited alone (its context path, its application name) is picked up by the next run, even one with no indexed file changed, and under `--watch` by the run its save starts: that run relinks the calls when the repository's service names or context paths differ from those it recorded last. Verbs must agree (`ANY` matches all), `{variable}` segments match any value, at least one literal segment must match exactly, and the most literal endpoint wins (`/items/{id}` over `/items/export`); when several endpoints match equally well nothing is linked. Imperative calls are recognised textually (`put` / `delete` only on a receiver declared as `RestTemplate` / `RestOperations`), belong to the method containing them, and their URL is evaluated from literals, concatenation, Kotlin templates, constants (declared in the same file or, as for the endpoints, in another file of the repository, which the client follows on incremental runs), `@Value("${…}")` fields and parameters, those of the class making the call, `URI.create`, `String.format` and `UriComponentsBuilder` / `uriBuilder` `path(…)` calls: an unknown leading part (a `baseUrl` variable) stands for scheme and host, an unknown later part for a `{variable}` segment (`"/items/" + id` → `/items/{id}`), and a relative URL takes the base of the file's single `baseUrl(…)` / `rootUri(…)` builder call. Test code is skipped. Not covered yet: Java's `HttpClient`, base URLs set by code of another file (treated as unknown; a constant holding one is resolved), and a change to a client's configuration alone (re-index with `--clean`).
- **`list_repositories`** / **`knot repos`**: Repository inventory. List every indexed repository along with its entity count, file count, build system, and primary language — the most common language of its source code, within its build system's family when present (a Cargo crate vendoring C++ is Rust); documentation, markup (the `className` tokens of a `.tsx` file included) and stylesheets never outnumber the code. Supports optional case-insensitive name filtering via `--filter` (CLI) or `filter` parameter (MCP). Useful for orientation, sanity-checking indexing runs, and discovering which languages and build systems are present in the workspace.

**🧩 Reference Resolution**
- **Calls on a value**: `repo.find()` is the `find` of the type of `repo`, in every language. The type is the one the file writes (a field, a parameter, a variable, a return type) or shows by what the value is given (`new Repo()`, a cast, a function of the file, a builder: `Request.builder().url(u).build()`), each name in its own scope. What a value is read from is followed through the files declaring it: `reply.getUsage().total()` is the `total` of the type `getUsage` returns, `options.log.info()` that of the field `log`, and so are an inherited member, a property and its getter, an imported constant, a function of another file, and the items of a container (`all[0].info()`, `all.forEach((it) => it.info())`, `for (var u : reply.getAll())`, `map.get(k)`). In Python, `with opened() as repo` has the type the generator of a `@contextmanager` yields (`Iterator[Repo]`, `Generator[Repo, None, None]`), and what a method annotated `-> Self` returns is an object of the class it is called on. A run that changes the type of a member binds again the unchanged files reading it. A type leads to its own methods and to those of its supertypes, and to nothing else. A value whose type the file does not tell is taken for one of the type it is named after (`userRepo.find()`), then for one of the only type declaring the method, never when the standard library of the language has a method of that name (`push`, `map`, `get`). Not followed: a member of a type that another repository declares, a library indexed as a dependency included, when no name tells its type. In Rust, only the functions, fields and containers of the file itself are read.
- **Functions handed over**: a function given as a value (`register(handle)`, `.open = my_open`, `bus.Done += OnDone`, `register(::handle)`, `onClick={onSave}`) has a `REFERENCES` edge from what hands it over, in every language but Groovy, so a callback is not reported as unused. A variable or a parameter of that name is no function.
- **Deterministic edge targets**: when a reference matches several candidates at once — a receiver call whose FQN search hits a method name reused across module paths (`pkg.alpha.Widget.render` vs `pkg.beta.Widget.render`), a short class name that suffix-matches several fully-qualified classes (`pkg.alpha.ChatModel` vs `pkg.beta.ChatModel`), or a VCL `include` whose basename matches several files (`alpha/shared.vcl` vs `beta/shared.vcl`) — the edge always lands on the same target. Candidates are ranked by a total order: a target declared in the caller's own file first, then the lexicographically smallest FQN, then, among the declarations of one FQN, the first by file path and line. What several files declare under one FQN (a C# namespace or `partial` class, a class of the same name in two Python modules) is therefore always linked the same way, whatever files a run re-indexed, and two `--clean` runs of one tree give the same edges. Recall is unaffected: an edge is created whenever at least one candidate matches, and only the *choice* of target among genuinely ambiguous candidates is decided. Cyclic re-export aliases collapse to the smallest UUID in the cycle and are fully path-compressed, independently of hash-map iteration order.
- **Modules with classes of one name**: two modules of a repository may each declare a `com.qa.Service`, in Java, Kotlin or Groovy, and so may two projects of C#. Code is linked to the one its own module declares, else to that of the nearest module by directories, and so are the superclasses, the overrides and the members of each: `knot callers` lists the callers of `orders` under the `Service` of `orders`, never under that of `billing`. A method that only the class of another module has gets no edge. A module is the directory holding `src`, or that of the file where there is none; a C# project is that of a `.csproj`, whose files may each hold a part of a class. The dependencies the build files declare between modules are not looked at. A C# extension method, and a file under no `.csproj`, are seen from every project.

**🏗️ Multi-Language Support**
- **Java**: Full AST extraction with package-aware FQN resolution (e.g., `com.example.app.UserService`; a member of a nested class carries every class around it and is enclosed by the innermost one, `com.example.app.Outer.Worker.execute`, so its `super.m()` / `this.m()` calls walk `Worker`'s hierarchy — Kotlin and Python alike), class inheritance (`EXTENDS`), interface implementation (`IMPLEMENTS`), records (indexed as classes, with their `implements` clause and methods) and enums with the interfaces they implement, annotation tracking (annotation types, `public @interface CacheEvict`, are indexed as interfaces, and an annotated method references the annotation type, so `knot callers CacheEvict` or `"@CacheEvict"` lists it; one written with its package, `@com.acme.Audit`, is that one, whichever `Audit` the file imports), and declared-type receiver resolution for fields (including `this.field`), record components, method/lambda/catch parameters, local, loop and try-with-resources variables, and pattern variables (`instanceof Type x`, `case Type x`). Scoping is respected: an inner declaration with the same name shadows the field even when its type is unknown (`var`, untyped lambda parameters, multi-catch), so the field's type is never applied to a different variable. Calls and method references (`expr::method`) on interface-typed fields resolve to the interface declaration regardless of variable naming, while hierarchy-aware resolution links inherited interface methods. `super.m()` starts above the class, or at the interface or above the enclosing class it names (`Left.super.m()`, `Outer.super.m()`): it never calls the override around it, and calls nothing when no indexed supertype declares `m`. Calls to overloaded methods bind by argument count within the receiver class and its supertypes (`foo.bar(1, 2)` → `Foo.bar(int, int)`, varargs and default parameters accepted), never to a same-name/same-arity method of an unrelated class. Arity narrows name-only candidates but never picks a target on its own. A `var` local takes its type from a `new` initializer (`var r = new TextRenderer()` → `TextRenderer`, so a third-party type leaves the call unresolved), and a call on the `new` expression itself (`new TextRenderer().render()`) is typed the same way, unless the type is written with its package. A receiver typed by a member type written through its outer type (`Outer.Zeta zeta`, `var z = new Outer.Zeta()`, `new Outer.Zeta().execute()`) binds within the `Outer` the file imports or its package declares: `zeta.execute()` never reaches a same-named `Outer.Zeta` of another package, and a method that `Outer.Zeta` does not declare binds to nothing. A nested type may be named by what its outer type inherits (`class Builder extends AbstractBuilder`). A receiver whose type stays unknown (`var m = factory.create()`, untyped lambda parameters) binds by method name alone only to a method whose type is visible from the caller's file — in the caller's package, imported (single-type or on demand), or nested in an imported type; Kotlin applies the same rule (top-level functions must be imported or in the caller's package).
- **Kotlin**: Complete support for Kotlin codebases with classes, interfaces, objects, companion objects, functions, methods, and properties. What the tree-sitter-kotlin-ng grammar cannot read (soft keywords as names, `$$"…"` strings, context parameters, guards of `when`, a member on the line of a closing brace) is read as well. FQNs carry the file's `package` (`com.example.app.Config.load`, top-level functions `com.example.app.bootstrap`), so same-named types in different packages stay distinct for `find_callers`, `explore_file`, search and `OVERRIDES`. Calls carry their argument count (a trailing lambda counts as one), so calls to overloaded methods bind by arity within the receiver class and its supertypes. A supertype may be written through its outer type or with its package (`class Screen : LoginContract.View`). `super.m()`, `super<Left>.m()` and `super@Outer.m()` start above the class, or at the supertype they name, and `repo!!.m()` is a call on `repo`, as `repo?.m()` is. The members of an object expression are named after it (`com.example.app.Page.start.<anonymous@5>.run`), and are the only callers of what they call.
- **C#**: Full C# support via `tree-sitter-c-sharp`. Extracts classes, interfaces, structs, records (both `record class` and `record struct`), enums, methods, constructors, properties, fields (with `const` detection), delegates, events, indexers, operators, local functions, and namespaces with `CSharp*` entity kinds. Namespace-qualified FQNs (`MyApp.Services.UserService.GetUserAsync`) work across both file-scoped (C# 10+) and block-form namespaces, including nested namespaces and nested types. The `base_list` heuristic splits `: Base, IFace` into `EXTENDS`/`IMPLEMENTS` using the `IPascalCase` convention (structs and interfaces are deterministic), generic arguments are stripped (`IRepository<User>` → `IRepository`) while a namespace written in the base list is kept (`: Qa.A.IStore, Qa.B.IStore` implements both same-named interfaces, and each is overridden), XML doc comments (`///`) become docstrings, and attributes (`[Obsolete]`) are captured as decorators. Calls through field-typed receivers (`_repo.Find()`, `this._repo.Find()`, and through the null-conditional operator, `_repo?.Find()`) resolve to the exact implementation method, and so do calls through parameters and locals, whose declared type (or the type a `var x = new T()` creates) shadows a same-named field: `s.Save()` on an `IStore s` binds to `IStore.Save`, never to another interface's `Save` that a class implements explicitly beside it. `foreach`, pattern (`o is IArchive a`), `out`, `using`, `catch` and lambda variables are locals too, each visible in its own scope only, so two blocks may declare the same name with different types, and `this.a` is always the field; a bare call to an inherited method (`Title()`) binds through the enclosing type's base classes as `this.Title()` does (so do Java, Kotlin and Groovy bare calls), and `base.M()` / `this.M()` in a nested type walk that type's own hierarchy, not the outer type's. A base class named without a namespace resolves in the namespaces enclosing the type first (`Qa.Two.Page : Base` extends `Qa.Two.Base`, then `Qa.Base`), as Java and Groovy ones resolve in their own package, so an inherited call never reaches a same-named base class of another namespace, package or language. A `using` written inside a namespace is read from there: in `Qa.Two.Setup`, `using Topology;` brings in the types of `Qa.Two.Topology`. So is a `using static`, which brings in the static methods, the constants and the nested types that its class declares, never those of another class whose path ends alike. A name alone in a pattern (`case Limit:`, `x is not Limit`) is the constant or the type of the innermost scope that has one, what the class inherits included; in `x is Limit`, a type comes before any constant. C# `virtual`/`override` plus interface implementation produce method-level `OVERRIDES` edges; an explicit interface implementation (`void IStore.Save(int x)`) overrides only the interface it names, and a public method of the same name beside it only the others. The parts of a `partial` type in one project are one type: a method overrides what the base list of any part names. **MSBuild/NuGet**: `.csproj` files are parsed for project identity and dependencies (Central Package Management via `Directory.Packages.props` is supported); C# repos get `build_system: "nuget"` in the Repository node instead of the prior `"none"`.
- **TypeScript/TSX/CTS**: Complete support for modern JavaScript/TypeScript codebases, including CommonJS TypeScript files. Calls bind to the overload signature whose arity matches (`bar(a): T; bar(a, b): T`); a `this:` parameter is not counted. `this.m()` binds to the enclosing class's method or, failing that, to the nearest superclass declaring it. Each class member reports only the decorators written directly before it (`@computed`, `@action`, `@Get(...)`), never those of an earlier member, and a method references its decorators, lowercase ones (`@logged`) included, so `knot callers "@Transactional"` lists the methods a decorator function decorates. A `this.x` read, write or argument that is not called is a member access: it produces a `REFERENCES` edge to a field (so `find_callers` on a field lists its readers and writers as references, not invocations) and a `CALLS` edge only to a getter or method (`this.total`, `app.use(this.handler)`); `this.m()` stays a call. Imports, factories and object literals are followed as in JavaScript, below
- **JavaScript/Node.js**: Vanilla JS, Node.js, and module systems (`.js`, `.mjs`, `.cjs`, `.jsx`). Arity never constrains call resolution in JavaScript, where every parameter is optional. In both JavaScript and TypeScript, a `const` / `let` / `var` declared inside a function, method or arrow body is a local and is not indexed; module-level constants, class fields, generator functions, `#private` members and local function definitions are, and each is the caller of what it calls. So are the functions of an object (`const nav = { back: () => {…} }`), those of a prototype (`Pump.prototype.start = function () {…}` is `Pump.start`) and `declare function`; a method of an object that is a class field carries the field (`Page.store.open`). Function locals and parameters passed as call arguments are treated as values rather than callbacks, and receiverless calls obey module visibility (same-file or imported callable), so locals never bind to fields of unrelated modules. A call to a function imported from a relative module (`import { helper } from "./a.js"`, `"./a"`, `require("../b")`; a TypeScript source imported as `.js` included) binds to the function that module declares, never to a same-named function of another file; when the module declares none, to one in the directory of the same name, which a barrel (`./lib` → `lib/index.js`) may re-export. A default import is what its module exports by default, whatever the importing file calls it: `import Power from "./engine"` is the `Engine` that `engine.js` exports with `export default`, `export { Engine as default }` or `module.exports`. The dots of a module's name are part of it (`./user.service` is `user.service.ts`, never `user.ts`). A module imported whole under another name (`const Motor = require("./engine")`, a default import) and a class imported under another one keep their target when the importing file is re-indexed alone. A renamed import (`import { helper as h }`, `const { helper: h } = require("./a")`) binds a call to `h()` the same way, to what the module declares as `helper`, never to an `h` it also declares nor to the caller's own `helper`. A path alias (`@/utils`, `~/db`, `#db`) and the name of a package of the repository (`@acme/db`, by the `source`, `main`, `module`, `types` or `exports` of its `package.json`) lead to that module; what a package outside the repository gives binds to nothing. Modules are followed through any number of `export … from`, `export * from`, `import * as db` and `module.exports = require(…)`. What a function or an object literal gives is followed too: `const clock = makeClock(); clock.start()`, `const { copy } = useCopy()`, `const api = { open() {}, stop: halt }`. A call of a constant (`const useStore = create(…)`) is a `CALLS` edge to it, and the names a module destructures (`export const { use: useLanguage } = createContext()`) are constants. An object has the methods written in it and those of what it is made of (`{ ...base }`), and a constructor function those of its prototype: the ones written for it, then those it is given (`Object.assign(Valve.prototype, base)`), then those it inherits (`Object.create(Pump.prototype)`, `util.inherits(Valve, Pump)`), from a function of its file, of another one or of a package (`util.inherits(Valve, events.EventEmitter)`): a method none of them has is never that of another one of the file, unless it is written in an object without a name (`mixin({ run() {} })`, `module.exports = { run() {} }`), which anything may be given. Only when the file does not tell what the parent is (`util.inherits(Valve, make())`) is the method looked for by its name
- **Hybrid Web Ecosystem**: Cross-language linking between JavaScript, HTML, and CSS for full-stack SPA analysis. Every class that `el.classList.add("a", "b")` or `el.className = "a b"` names is linked to its rule
- **HTML**: Custom elements (Web Components, Angular), `id` and `class` attribute indexing for cross-language CSS search. Each `<script src>` and stylesheet `<link href>` is an `import(<path>)` entity linked by `IMPORTS_SCRIPT` / `IMPORTS_STYLESHEET` to the first entity of the file it loads (its `<module>` entity when it has one): a relative path is taken from the page's directory, a root-relative one (`/js/app.js`) from that directory and each one above it up to the repository root; URLs (`https://…`, `//cdn…`) link nothing, nor does a file with no entity. A change to an imported file, or its creation, re-indexes the pages importing it
- **JSX/TSX Attributes**: Extracts `id` and `className` from React components for unified HTML/CSS discovery
- **CSS/SCSS**: Stylesheet indexing with class/ID selector extraction and variable tracking (CSS/SCSS variables, mixins, functions)
- **Rust**: Struct, enum, union, trait, function, method, module extraction with trait implementation tracking (IMPLEMENTS relationships) and macro invocation references. A type is linked to the traits implemented for it in any file of the repository, whether the `impl` block names them or writes their path (`impl crate::store::Store for crate::Disk {}`); a trait of a crate outside the index (`std::error::Error`) is never taken for a homonym. A call belongs to the innermost function around it: a `const`, `static` or `fn` declared in a function body does not take the calls written after it. Methods are indexed with the qualified FQN `Type::method` (e.g., `KnotMcpHandler::new`, `WidgetA::new`, `Logger::new`) and qualified calls from top-level functions resolve to the right target by receiver. Method calls through `self`, a field path (`self.repo.save()`) or a call chain (`self.builder().finish()`, `x.iter().map(..).sum()`) produce CALLS edges: `self.m()` binds to the enclosing type by its crate-anchored FQN — for an impl block in another module than its type (`use super::Model; impl Model { … }` in `src/model/ops.rs`, or the type reached through `use super::*;` or written as a path, `impl super::Model { … }`), the type's own module, so its methods are `<crate>::model::Model::run` — and other compound receivers bind only when their last path segment names the type (`self.repo` → `Repo`). They never fall back to an unrelated method that merely shares the name, so std calls like `.collect()` or `.as_str()` stay unbound. A method called on a variable binds by the type its declaration writes or shows — a parameter, a `let` with a type, a constructor call (`new`, `default`, `from`, `from_…`, `with_…`) or a struct literal, references, `Box`, `Rc` and `Arc` aside —, whatever other types declare that method and whatever the variable is called: `len` on a `&Vec<u8>` or a `&str` never binds to the only `len` of the repository, and `p.len()` with `p: &Pcm` binds to `Pcm::len` even when `Ring` declares one too. In the `else` of an `if let`, a name is the outer variable again. The methods of a trait are found on the types it is implemented for, where the trait is in scope, and on `dyn Trait`, `impl Trait` and type parameters bounded by it; a type implementing `Deref` keeps the lookup by name. So does one given by a function or a field of the same file, or an item of its container (`for node in tree()` with `fn tree() -> Vec<tree_sitter::Node>`): a type of another crate leads to nothing. A variable whose type is not told there binds by name when one type alone declares the method, or, for a name std types share (`collect`, `len`), when nothing else in the repository has it. A function or method without `pub` is called only from its module and those below it, and a call of a variable (`build(1)` after `let build = |x| …`) names no function. Braced import/use capture — `use foo::{Bar, Baz}` and `use foo::Bar as Baz` produce explicit REFERENCES edges for all imported names, including traits imported solely to bring methods into scope. A type named through a `use` or written as a path (`use crate::beta::{Config}`, `use super::beta::Error as BetaError`, `fn f(c: crate::beta::Config)`) references the type of that module even when another module declares one with the same name, also through the `pub use` of a third module (`use crate::prelude::Store`). A call through a crate or module path (`coreb::util::helper()`, `crate::util::helper()`, `super::f()`, a module the file declares or a `use` brings in, inside a macro body too) binds to the function of that path, never to a same-named function of another crate or module. A raw identifier is the name it writes: `crate::r#type::parse()` is `<crate>::type::parse`, and `knot callers` takes either spelling. The library and each binary of a package are crates of their own: when `src/lib.rs` and `src/main.rs` both declare `helper`, each calls its own, and `demo::helper()` in the binary calls the library's. Explicit generic arguments change nothing to it (`Widget::make::<u8>()`, `crate::util::parse::<u8>()`), except that such a path into a crate outside the index (`serde_yaml::from_str::<T>()`) binds to nothing. All Rust entity FQNs are now anchored at the owning crate and module path (e.g. `knot::config::Config`, `knot::pipeline::parser::languages::rust::qualify_rust_fqns`), so two crates that declare a type with the same bare name no longer collide. Files outside `src/` (tests, benches, examples) receive a `__fixture::<path>::<Entity>` FQN prefix (e.g. `__fixture::tests::testing_files::sample::Config`), and files without a `Cargo.toml` ancestor receive `__loose::<path>::<Entity>`, preventing name collisions with real source entities. A method a trait defines is named after the trait (`<crate>::store::Store::describe`). CONTAINS relationships use `enclosing_class_fqn` for exact disambiguation when multiple entities share the same class name. The on-disk index state file (`.knot/index_state.json`) carries a `version` field; opening a state file from an older version prints an error with instructions to run `knot-indexer --clean`. Each Rust file records the crate it was indexed under: renaming `[package].name` re-indexes the crate's files on the next incremental run, and so does a `Cargo.toml` added over existing files (a nested crate taking them over), while a version or dependency bump re-indexes `Cargo.toml` alone. A file indexed by an earlier version records its crate the next time it is parsed.
 - **Python**: Full Python extraction with class, function, method support, constants, module-level imports, `ValueReference` tracking for keyword arguments, class inheritance (`EXTENDS`: the positional bases only — `class Model(Base, metaclass=Meta)` extends `Base` and references `Meta`, `class UserRepo(Repo[User])` extends `Repo` and references `User`), decorator extraction (`@property`, `@staticmethod`, `@route(...)`, `@dataclass`; one read from an object is a call on that object: `@registry.register("a")` is the `register` of the type of `registry`, and `@router.delete("/items")`, of a third-party `router`, is never the `delete` the file declares or imports), generic type hints (`List[str]`, `Optional[Dict]`, `*args`/`**kwargs`), Py2/Py3 exception syntax compatibility, and `self.method()` resolution with inherited method walking. Nested classes and their members are qualified by every enclosing class (`Outer.Worker`, `Outer.Worker.execute`). Captures `class_definition`, `function_definition` (including async via optional `async` modifier), lambda assignments, and distinguishes methods from functions via parent context detection. A name is followed through the modules giving it: `import app.codegen as cg; cg.add(x)`, `from . import db`, what a package takes from its modules (`from .generator import add` in `__init__.py`, `from .gen import *`). What a function imports is known in that function alone (and in those written in it), before what the module imports under the same name. A constant of a class carries the class (`P.LIMIT`); a function declared in a method does not. **Class instantiation (`ClassName(...)`) is automatically redirected to `ClassName.__init__`** so `find_callers ClassName.__init__` lists every constructor call site (with fallback to the nearest inherited `__init__`, however many levels up the extends chain; `super().__init__()` walks it the same way); only class/struct kinds trigger the redirect — functions keep the legacy behavior. The `__init__` is looked up from the class's FQN, so `Outer.Worker(1)` calls `Outer.Worker.__init__`, never the `__init__` of a `Worker` nested in another class. A dotted receiver names its type by its longest suffix declaring the callee: `models.Outer.Mid.Leaf(3)` resolves through `Outer.Mid`, never a `Mid` nested in another class.
- **Groovy**: Full Groovy language support via a lexical parser: declarations and calls are read from the tokens of a file, wherever its lines break. Extracts classes, interfaces, traits, enums, typed/`def`/quoted methods (incl. Spock specs), constructors, closures, script-level variables, fields/properties with visibility modifiers, nested classes, and decorators. Tracks package FQN and enclosing class relationships. Multi-line signatures (closure default params), assignment-vs-declaration disambiguation, innermost assignment for nested closures, UUID collision fix for duplicate method names, `find_callers` accurately tracks private methods including those in anonymous `new AnAction` closures. **Inheritance tracking:** emits `EXTENDS`/`IMPLEMENTS` reference intents for `class`/`interface`/`trait`/`enum` headers (single-line and multi-line) so `find_callers` surfaces real nextflow-style hierarchies — qualified parents (e.g. `extends nextflow.plugin.BasePlugin`) and generic-argument stripping (e.g. `extends AbstractRepo<Order, Long> → extends AbstractRepo`) are supported, and generic bounds (`class Box<T extends Comparable>`) are correctly **not** promoted to inheritance edges. **Property accessors:** bare property declarations (`Path baseDir`, `boolean cacheable`) are now indexed as `GroovyProperty`, and compiler-generated `getX`/`setX`/`isX` accessors are synthesised as first-class method entities so `OVERRIDES` edges link Groovy properties to interface getter declarations. Comment-stripping prevents Javadoc continuation lines (`* The pipeline script name`) from producing phantom entities or corrupting scope tracking, and so for the text of a string, of a `"""` block or of a pattern: it declares nothing, and its braces close no class. Calls whose only argument is a trailing closure (`parts.each { ... }`, `withLock { ... }`) are detected with arity one, with or without a receiver. Parenthesized calls carry their argument count (trailing closures included; named arguments, spreads and multi-line argument lists stay uncounted), and a trailing array parameter accepts varargs, so overloads bind by arity. Calls written on a method's declaration line — one-line methods such as `String wide(Formatter f) { f.format('x', 80) }`, including calls inside a one-line closure — belong to that method; the declaration itself (the method's name, its typed parameters) is never reported as a call. A receiver call `a.b(..)` is reported once, with its receiver, so a call on an unindexed type never binds to a repository method by its bare name.
- **Build Systems**: Maven `pom.xml` (dependencies + plugins via roxmltree; a project without a `groupId` or a `version` of its own has those of its `<parent>`; `${project.groupId}`, `${project.version}` and the properties the file declares have their value in a coordinate; a plugin without a `groupId` is one of `org.apache.maven.plugins`), Gradle `build.gradle` and `build.gradle.kts` (deps + plugins + tasks, the same for what both languages can write; a dependency as one string or as a `group`/`name`/`version` map, on one line or several, in `platform(…)` too, but none on a project of the same build; `libs.nacos.client`, `libs.bundles.web` and `alias(libs.plugins.boot)` are the library, the libraries of the bundle and the plugin that `gradle/libs.versions.toml` declares at the root of the build; the plugins of `apply plugin:` and of a `plugins` block, `kotlin("jvm")` and `` `java-library` `` included; the tasks of `task`, `tasks.register`, `tasks.create` and `by tasks.registering`; nothing is read from a comment, `/* … */` over several lines included; the `group` and the `version` are those the project sets, in `allprojects` or an `if` too, never those of a task, a publication or another block; a subproject without one has the one that `subprojects` or `allprojects` sets in a build file above it, in either language, and a project that no build file gives one has the one in the `gradle.properties` beside its own, else in that of the root of the build, where the nearest `settings.gradle` is (`.kts` too); a `build.gradle.kts` is still a Kotlin source, with its functions and their calls, and nothing else beside a `build.gradle`, the one Gradle reads then; `core/core.gradle.kts`, named after its directory, is the build file of that project when it has no other; any other `*.gradle.kts` script declares no project, and one of the settings or of `init` nothing but Kotlin), `Jenkinsfile` pipeline (stages + steps, in either quote style), Cargo `Cargo.toml` (deps + workspace members + features; a renamed dependency, `net = { package = "acme-net" }`, is on the crate `acme-net`, also when the member takes it from its workspace with `workspace = true`; those of some targets alone, `[target.'cfg(unix)'.dependencies]`, included), and MSBuild `.csproj` / `Directory.Packages.props` extraction. MSBuild resolves project identity (`<PackageId>` → `<AssemblyName>` → file stem), reads it and the version from the `<PropertyGroup>`s of the project, emits a `BuildDependency` per `<PackageReference>` (its version in an attribute, in a nested `<Version>` or in none), and resolves Central Package Management versions from the nearest `Directory.Packages.props` ancestor, unless the project has a `VersionOverride` of its own for the package. UTF-8 BOMs are tolerated defensively. Identity marker `identity: package_id` is carried in the signature when the project has an explicit `<PackageId>` so the cross-repo resolver prefers published packages over depth-tied unmarked candidates. When several manifests sit at the same depth, the repository identity is picked deterministically (marker, then depth, then relative path), so it no longer changes between indexing runs. An incremental run ranks the manifests it re-parsed together with those already indexed, so editing a module's `pom.xml` alone leaves the root `pom.xml` as the identity. A `build.gradle` or a `build.gradle.kts` names its project after its directory or, at the repository root, after the `rootProject.name` of `settings.gradle` (`.kts` too), else the repository's directory.
- **Cargo.toml**: Rust package manager support with package metadata, features, workspace members, and multi-format dependency parsing (simple, table, git, path).
- **Configuration Files**: YAML (.yml/.yaml), JSON (.json, with the comments and trailing commas that TypeScript accepts in a `tsconfig.json`), and Java Properties (.properties) with leaf-key granularity: a YAML key keeps the text it has in the file, integers, floats and booleans included (`codes.200.description`, `registers.0x1F`, `versions.1.10`), and is the name of the entity as a whole (`1.10`, `app.kubernetes.io/name`), and a `.properties` key ends at its first `=`, `:` or whitespace; a `.properties` line continues only on an unescaped trailing backslash (`C:\\dir\\` ends its line), and a comment line never does. Special handling for package.json (detected by filename: npm dependencies as BuildDependency, `optionalDependencies` included, an alias being on the package it names, `"kit": "npm:@acme/ui-kit@^1.0.0"` on `@acme/ui-kit`, scripts as ConfigProperty, ProjectIdentity even for dependency-free library manifests).
- **Varnish Cache**: Hand-written parsers for `.vcl` (configuration), `.vtc` (test cases), and `.vcc` (VMOD C source). VCL extracts backends, probes, ACLs, subroutines (custom + built-in with `vcl_*` names, including one aggregator entity per multi-part built-in; the files defining built-in subs are re-indexed together, so an incremental run keeps that aggregator single), `import` directives (with `as` aliases and `from` paths), `include` edges (to the file at the path written, from the repository's root or from the including file's directory, else to the first file of that name; a file added later is linked to the files already including it), `unused` declarations, VMOD instantiations, and `req.backend_hint` assignments. VTC extracts `varnishtest`/`vtest` cases, servers, clients, varnish instances, logexpect blocks, barriers, and `-vcl+backend` synthesised backends (with `is_test_context`). VCC extracts `$Module`, `$Function`, `$Object`, `$Method` (a parameter list may span several lines; a parenthesis inside a quoted default value, `STRING open = "("`, neither opens nor closes it), `$Event` (recorded in its module's signature), `$Restrict` (recorded in the signature of the function or method it follows), ENUMs, and default parameters. References: `Calls` (a function or a method of a VMOD, written in any statement, its conditions and arguments included, is the one that VMOD declares), `Extends`, `Implements`, `References` (with intents `VclSubCall`, `VclBackendRef`, `VclProbeRef`, `VclAclRef`, `VclInclude`, `VclVmodImport`, `VclUnusedRef`, `ValueReference`); relationships: `UsesBackend`, `UsesProbe`, `UsesAcl` (the three to what any file declares, such as an included one), `Includes`, `ImportsVmod`, `DeclaredUnused`. The Fastly VCL dialect is detected and skipped (returns empty entities).
- **Kubernetes + Helm**: K8s manifest parsing (Deployment, Service, ConfigMap, Secret, Ingress, Namespace) with label/annotation tracking and cross-resource references (`REFERENCES` from a workload, a CronJob or a Pod to the ConfigMaps and Secrets its volumes mount, those of a `projected` one included, and from an Ingress to its backend Services, the default one included, within the namespace; a resource of the repository itself wins over a `--dependencies` repository's resource with the same namespace, kind and name, on incremental runs too). Each document of a multi-document (`---`) manifest is a resource, at its own lines. Helm chart indexing (Chart.yaml metadata, values.yaml key-value pairs, the keys as written, template variable extraction via {{ .Values.X }}, with trim markers or not, {{- .Values.X -}}); the chart of a values file or template is the nearest `Chart.yaml` inside the repository that discovery lists.
- **C/C++**: Complete C/C++ support with namespace-aware FQN resolution (`Engine::MyClass::start`), class/struct extraction, function/method tracking (destructors, `~Pump()` and `Pump::~Pump() {}`, pointer-to-pointer returns and definitions qualified by any number of scopes, `int eng::Pump::stop()`, included), unions, enums and `typedef struct`s, macro definition (object-like and function-like) and usage detection, type reference tracking (declarations, `new` expressions), class inheritance (`EXTENDS`) and full call graph analysis. A name is looked up as the language does: in the class and its bases, in the namespaces around, in those the file uses, with the types of the arguments. Macros the grammars cannot read (one before a declaration, an attribute, a block: `TEST(a, b) { … }`, an `#if` in the middle of a statement) are read, and what the text of a macro calls is called by the macro. A `typedef` or a `using` name is the type it stands for in every file (`using Engine = Motor;` in a header). A function of K&R C without a type (`main(argc, argv) char **argv; { … }`) is read, and the assembler of a header (`#ifdef __ASSEMBLER__`, `.macro … .endm`) is left out. A function's FQN comes from the namespaces and classes around it and the scope its own name is written with, never from a qualified name in its return type or body. Explicit template arguments do not hide the function a call names (`make<int>()`, `qa::clamp_to<int>(…)`, `r.get<int>(…)`). A `static` function of a source file, or one of an unnamed namespace, is called only from that file and from the files compiled with it (`#include "impl.c"`, at any depth); one defined in a header, from any file. A call on a receiver of unknown type reaches a method declared once in the repository — its overloads, or a header declaration and its definition, count as one — by the call's arity. Supports `.c`, `.h`, `.cpp`, `.hpp`, `.cc`, `.cxx`, `.hh`, `.hxx` extensions via tree-sitter-c and tree-sitter-cpp parsers. Includes intelligent auto-detection for `.h` headers to parse them correctly as C or C++ based on their contents.
- **Objective-C/Objective-C++**: `.m` and `.mm` files, and the `.h` headers holding Objective-C. Extracts classes (`objc_class`), protocols (`objc_protocol`), categories and class extensions (`objc_category`, named `Motor(Extra)` and `Motor()`), methods (`objc_method`), properties (`objc_property`, one for each name of `@property int width, height;`) and the functions, types and macros of C and C++. A method is named by its whole selector, `Motor::startWithSpeed:`; `knot callers` takes `startWithSpeed:`, `Motor::startWithSpeed:` and `Motor.startWithSpeed:`, and `Motor.boost` for a method without arguments. The members of a category are those of its class, and an `@implementation` is no second class. A message is a `CALLS` edge to the method of the type its receiver is written with (`[self.pump flowAt:3]`, `[[Motor alloc] initWithName:n]`, `[super log:x]`, `[it start]` on an `id<Startable>`), inherited ones and those of protocols and categories included; `self.speed = 3`, `[m setSpeed:3]` and `_speed` reach the property, and `@selector(tap:)` is a `REFERENCES` edge. Superclasses are `EXTENDS` edges and adopted protocols `IMPLEMENTS` ones. Blocks belong to the method they are written in, and Objective-C, C and C++ call each other. A message to a value of unknown type (`id`) reaches a method declared once in the repository, never one Foundation has too. A `.m` file of MATLAB declares nothing. Not followed: a property read by the name its `getter =` gives it, and the target of a swizzled method. The sources are read by the tree-sitter-cpp grammar, once written as C++ on the same bytes
- **Markdown**: Documentation indexing with `MarkdownDocument` (one per `.md`/`.markdown` file) and `MarkdownSection` (one per ATX heading H1–H6). Section bodies — including paragraphs, fenced code blocks, lists, and tables — are captured into `embed_text` for full semantic search over documentation content, not just heading titles. FQNs are hierarchical and file-scoped (e.g. `README.md::Setup > Installation > Linux`), so same-named headings in different files or under different parents disambiguate cleanly. Section boundaries respect heading depth: a section's body extends until the next heading of equal or higher level, ensuring `### Linux` under `## Installation` does not bleed into a sibling `## Configuration`. Headings with inline markdown (backticks, em-dash, links, emoji) parse without losing their bodies, and real `start_line`/`end_line` positions are computed via tree-sitter for each section.

**📚 Rich Comment Extraction**
- Captures docstrings (JavaDoc, JSDoc) preceding declarations
- Extracts inline comments within method/function bodies
- Respects nesting boundaries (class comments don't capture method comments)
- Intelligently aggregates comment blocks

**📊 Dual-Database Architecture**
- **Qdrant**: Vector search for semantic code understanding
- **Neo4j**: Graph relationships for structural navigation

**🚀 High Performance**
- **Parallel Streaming Pipeline**: Overlaps CPU-bound embedding with I/O-bound ingestion via MPSC channels
- **Incremental Indexing**: Uses SHA-256 hashes to skip unchanged files
- **Real-time Watch Mode**: Automatically re-indexes changed files in seconds via `--watch`
- **Embed-Text Recall**: Every entity's embed text carries its identifier surface — name, FQN and the camel/snake-case-tokenized form of both, plus the tokenized names of what it calls in its body. A function with no doc comment is still findable by the behaviour described in natural language ("authenticate user with email and password" surfaces a doc-less `login` through the `normalize_email` / `verify_credentials` vocabulary in its body). Rust signatures (`(email: &str, password: &str)`) survive extraction too. Requires one re-index when upgrading from an older index state version (automatic: old states are rejected with instructions).
- **CPU Parallelism**: AST extraction via Rayon
- **Scalable**: Configurable batch processing. A full index of 10,000 entities peaks at about 0.7 GB of memory with the default model, and at 1.3 GB with BGE-base
- **Performance Benchmarking**: Multi-level validation framework
  - *Unit benchmarks*: Criterion-based benchmarks for parse, embed, and graph write throughput (`benches/`)
  - *E2E benchmarks*: Time and peak memory of full indexes, one build against another (`tests/benchmark_e2e.sh`)
  - *CI regression tracking*: Every change is timed against the last release, on the same machine, and fails when it is over the tolerances (`scripts/compare_perf_metrics.sh`)
  - *Token efficiency*: LLM token cost of knot answers vs reading source files (`scripts/token_savings_benchmark.py`) — see [Token Efficiency](#-token-efficiency--measured-not-claimed)

---

## 🛠️ Installation

### Prerequisites

| Component    | Version | Notes                              |
|--------------|---------|-----------------------------------|
| Docker       | 20.10+  | For running Qdrant and Neo4j      |
| qdrant       | 1.x     | Vector database (docker)          |
| neo4j        | 5.x     | Graph database (docker)           |

### Option A: Pre-compiled Binaries (macOS & Modern Linux)

Go to the [Releases](https://github.com/raultov/knot/releases) page and download the native executable for your platform.

**Install knot binaries (CLI, MCP server, and indexer):**
```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/raultov/knot/releases/latest/download/knot-installer.sh | sh
```

**Install agent-skills for your AI (Optional):**
Paste this into your LLM agent (Claude Code, OpenCode, Cursor, etc.):
> Install the knot agent skills by following the instructions at: https://raw.githubusercontent.com/raultov/knot/master/README.md

The first command installs the `knot` binary to your PATH. The second (optional) allows your AI assistant to automatically download the agent skill index (`.knot-agent.md`) and run the installer to extract comprehensive guides for using knot CLI with AI agents and code analysis tools.

**System Requirements:**
- **Linux**: glibc 2.38+ (Ubuntu 24.04+, Debian 13+, Fedora 39+, Arch) and an x86-64 CPU with AVX
- **macOS**: Modern versions supported
- **Windows**: Use Docker (Option B)

Older glibc (Debian 12, Ubuntu 22.04) or a CPU without AVX: build with the `ort-load-dynamic` feature ([Option E](#option-e-build-against-a-shared-onnx-runtime-older-glibc-cpus-without-avx)).

### Option B: Docker (Universal Compatibility)

Docker images provide universal compatibility for **any Linux distribution** and **Windows**.

#### Docker Installation (All Binaries)

**Build the image:**
```bash
docker build -t knot:latest . --network=host
```

**Run the indexer:**
```bash
# Use --network host to connect to databases running on your host machine
docker run --rm \
  -v /path/to/your/repo:/workspace \
  -e KNOT_REPO_PATH=/workspace \
  -e KNOT_NEO4J_PASSWORD=your-password \
  --network host \
  knot:latest \
  knot-indexer
```

**Run the CLI tool:**
```bash
docker run --rm \
  -v /path/to/your/repo:/workspace \
  -e KNOT_REPO_PATH=/workspace \
  -e KNOT_NEO4J_PASSWORD=your-password \
  --network host \
  knot:latest \
  knot search "user login flow"
```

**Run the MCP server:**
```bash
docker run --rm \
  -e KNOT_REPO_PATH=/workspace \
  -e KNOT_NEO4J_PASSWORD=your-password \
  --network host \
  knot:latest \
  knot-mcp
```

**Note:** Uses Debian Trixie (glibc 2.38+) and includes ONNX Runtime for full functionality.

---

### Option C: Install via Cargo

```bash
cargo install --locked --git https://github.com/raultov/knot knot
```

The last `knot` is the package: the repository holds a second one, a development tool, and Cargo
does not choose between them.

`--locked` builds with the `Cargo.lock` of the commit being installed, so the embedding stack
(fastembed, the ONNX Runtime bindings and tokenizers) is the one knot was tested with. It does
not choose the commit: `--tag vX.Y.Z` or `--rev <commit>` does. A crate that uses knot as a
library resolves its own lock file.

### Option D: Build from Source

**1. Start infrastructure with Docker:**
```bash
docker compose up -d
```

One stack serves every repository of the machine. Another one on the same machine, such as
knot-server's or that of a second checkout, publishes the same ports (7474, 7687, 6333 and
6334). To run both, give this one its own in an `.env` file beside `docker-compose.yml`, with
a project name too when both checkouts are in directories of the same name:

```bash
COMPOSE_PROJECT_NAME=knot-2
KNOT_NEO4J_HTTP_PORT=8474
KNOT_NEO4J_BOLT_PORT=8687
KNOT_QDRANT_REST_PORT=8333
KNOT_QDRANT_GRPC_PORT=8334
```

knot then needs `KNOT_NEO4J_URI=bolt://localhost:8687` and `KNOT_QDRANT_URL=http://localhost:8334`.

**2. Clone and build:**
```bash
git clone https://github.com/raultov/knot
cd knot
cargo build --release
```

The repository pins Rust **1.100.0** in `rust-toolchain.toml`, so a `rustup`-managed
installation selects that compiler automatically (it is downloaded on the first
build). The Docker build stage uses the matching `rust:1.100-slim-trixie` image.

**3. Configure:**
```bash
mkdir -p ~/.config/knot
cp .env.example ~/.config/knot/.env
$EDITOR ~/.config/knot/.env  # Set KNOT_REPO_PATH and Neo4j credentials
```

**4. Index a codebase:**
```bash
./target/release/knot-indexer
```

**5. Query via CLI:**
```bash
./target/release/knot search "your query"
```

**6. Start the MCP server:**
```bash
./target/release/knot-mcp
```

### Option E: Build Against a Shared ONNX Runtime (Older glibc, CPUs Without AVX)

By default, the build downloads a prebuilt ONNX Runtime and links it statically into every binary. That library needs glibc 2.38+ and libstdc++ 13+ to link (`undefined symbol: __isoc23_strtol` on Debian 12), and an x86-64 CPU with AVX to run (`Illegal instruction` on, for example, a Celeron J3455). Rebuilding from source does not help, because the same prebuilt library is linked again.

The `ort-load-dynamic` feature downloads and links nothing. The binaries load Microsoft's official shared library at run time instead, and that library picks its CPU kernels at run time:

```bash
cargo build --release --features ort-load-dynamic

# ONNX Runtime 1.31 or newer: the version the bundled `ort` targets.
# Microsoft's official build, from its NuGet package (a zip archive).
curl -L -o onnxruntime.nupkg https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.31.0/microsoft.ml.onnxruntime.1.31.0.nupkg
sudo unzip -j onnxruntime.nupkg 'runtimes/linux-x64/native/*' -d /opt/onnxruntime/lib
export ORT_DYLIB_PATH=/opt/onnxruntime/lib/libonnxruntime.so
```

- `ORT_DYLIB_PATH` names the library file. Without it, `libonnxruntime.so` (`libonnxruntime.dylib` on macOS, `onnxruntime.dll` on Windows) is looked up next to the executable, then by the system loader.
- `knot-indexer` and `knot-mcp` load the embedding model at startup and `knot search` when it runs, so they need the library. A missing or too old one stops them there, before any model download, with an error that names `ORT_DYLIB_PATH` and the minimum version. The other `knot` commands need neither the library, the model nor Qdrant.
- Library consumers forward the feature: `ort-load-dynamic = ["knot/ort-load-dynamic"]`. The embedding stack (fastembed, ONNX Runtime) is always part of the library, since `knot` and `knot-mcp` embed queries too; the default `indexer` feature only builds the `knot-indexer` binary, so a consumer may set `default-features = false`.
- `--all-features` turns this feature on. Build release binaries without it unless a shared library is available where they run.

---

## 📖 Usage

### 🤖 Install Agent Skills (For AI Agents)

**Option A: Let an LLM do it**

Paste this into any LLM agent (Claude Code, OpenCode, Cursor, etc.):

> Install the knot agent skills by following the instructions at: https://raw.githubusercontent.com/raultov/knot/master/README.md

**Option B: Terminal (Manual)**

```bash
curl -sO https://raw.githubusercontent.com/raultov/knot/master/.knot-agent.md && curl -fsSL https://raw.githubusercontent.com/raultov/knot/master/scripts/install-agent-skills.sh | bash
```

### 📥 Quick Downloads (Binaries)

**Download knot binaries (CLI + MCP server):**
```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/raultov/knot/releases/latest/download/knot-installer.sh | sh
```

### 📖 Agent-Skills Guides

Comprehensive documentation for using knot tools. The agent skills installer extracts
the guides of [`docs/agent-skills/`](docs/agent-skills/):
- **search.md** — Semantic code discovery guide with examples
- **callers.md** — Reverse dependency lookup with critical usage rules
- **explore.md** — File anatomy inspection guide
- **files.md** — Indexed file listing guide
- **endpoints.md** — HTTP endpoint catalogue guide
- **deps.md** — Repository dependency graph guide
- **repos.md** — Indexed repository inventory
- **workflows.md** — Common patterns and best practices

For quick reference without downloading, see [`.knot-agent.md`](.knot-agent.md).

The two bundles the installers read, `.knot-agent-skills.tar.gz` and the
payloads of `.knot-agent-skills.sh`, are generated from `docs/agent-skills/`
by `scripts/build-agent-skills.sh`; `make check` and CI run it with `--check`
and fail when a bundle differs from the directory.

---

### Using the CLI

The **knot CLI** provides the same capabilities as the MCP server via command-line commands, making it ideal for:
- Terminal-only environments
- Bash scripting and automation
- CI/CD pipelines
- Direct integration with other tools

Output piped into a reader that quits early (`knot repos | head`, `| grep -q`) ends the command quietly with status 0.

**Three main commands:**

#### `knot search` — Semantic Code Search
```bash
knot search "user authentication" --max-results 10 --repo my-app
knot search "user authentication" --max-results 20 --repo "app-a,app-b"  # Union across repos
knot search "user authentication" --max-results 20 --repo all              # All indexed repos ('all' or '*')
knot search "user authentication" --kinds definition                        # Only functions/methods/types
```
Find code entities by meaning, class names, docstrings, or comments.

Ranking is kind-aware: function/method/class/struct definitions outrank
markdown docs, test files, config properties and build-dependency entities
for natural-language queries, and callers/helpers are shown as context
attached to a definition — never as substitutes. The shared entry point of
the highest-ranked helpers outranks those helpers, and an entity merely
named after a generic verb (`find`, `get`, `create`, `build`, `acquire`, …)
does not win on the bare verb unless its container (FQN) corroborates the
query. Use `--kinds` to narrow the
result types (aliases: `definition`, `callable`, `class`/`type`/`struct`, or
exact kinds like `rust_function`).

#### `knot callers` — Reverse Dependency Lookup
```bash
knot callers "LoginService" --repo my-app
knot callers "LoginService" --repo "auth-service,billing-service"
knot callers "LoginService" --repo all
knot callers "com.x.Foo.bar(int, int)"                    # One overload by parameter types
```
Find all code that references a specific entity (dead code detection, impact analysis, call chains). Whenever the query resolves to more than one target sharing that name, results are automatically grouped by target (`### Target: <fqn> at <file>:<line>`) with file locations and signatures — including when only one of the homonyms has callers.

Overloads share one FQN in the index, and a trailing parameter list of types addresses a single one: `com.x.Foo.bar(int, int)` resolves `com.x.Foo.bar` with the usual tiers, then keeps the overloads whose declared parameter types match — simple type names (`List`, not `java.util.List`), a nullable `int?` told apart from `int` when both overloads exist, generic arguments compared only when written (`List` matches `List<String>`), arrays and varargs as `[]` or `...`, and `name: Type` accepted for Kotlin/TypeScript. When no overload matches, the answer lists the declared ones (`No overload of com.x.Foo.bar takes (String). Declared overloads: …`). The bare FQN still returns every overload, each labelled by its parameter list (`### Target: com.x.Foo.bar(int, int)`). Works on existing indexes: no re-index is needed.

Target resolution is **code-only by default**: documentation, configuration, build-system and Kubernetes/Helm entities (`markdown_section`, `config_property`, `build_dependency`, `cargo_package`, `project_identity`, `k8s_*`, `helm_*`, …) can never be presented as resolved targets. When the filter removes matches the response discloses them (`Non-code matches hidden — N entities …`) and names the fix (`kinds=all` to include them). A fuzzy query like `cargo` no longer fills the target list with `Cargo.toml` metadata. Fuzzy matching is also **case-insensitive**, so `hikari` finds `Hikari`-named artifacts. Queries shorter than 4 characters resolve by **anchored name prefix** rather than substring: `knot callers use` returns `useSearch`, `useSources`, `useSaveCv` and friends without dragging in every `*STATUSES` constant that merely contains `use`. Queries of 4+ characters keep the case-insensitive fuzzy substring fallback. Override the scope with `--kinds all` / MCP `kinds:"all"`, or pass an explicit allow-list (`--kinds callable`, `--kinds build_dependency`).

The buckets cover every edge type the pipeline produces: Calls, Extends, Implements, References, **Macro calls** (Rust `MACRO_CALLS`), **DOM references** (JS → HTML element id), **CSS class usage** (JS → CSS class), script/stylesheet imports, the VCL edges (uses backend/probe/acl, includes, VMOD imports, declared-unused), **HTTP routes** (`ROUTES_TO`: the endpoint serving a handler), **HTTP callers** (`HTTP_CALLS`: the HTTP client calls hitting a handler's endpoint, heuristic) plus Overridden by / Overrides / Dispatched calls — so `init_vec`'s macro call sites and `app-container`'s JS manipulators now show up instead of a false "may be unused".

Every answer is **self-labeling**: the resolution block names each target's repository as `(repo: <name>)`. When every reference belongs to one repository, the `Found` line names it once; when the scope spans several, every row carries its own `(repo: <name>)`. The Markdown answer is **compact** (#52): one line per row, with the signature on that line when it is not empty, and a file's `<module>` row (its import) folded into the file's other rows. References made from test code (test files, Rust `#[cfg(test)]`) are included in every count but listed only with `include_tests: true` (CLI `--include-tests`); each group then ends with `+N in tests`. The JSON output is unchanged and lists every row, now with an `is_test_context` field.

```markdown
# References to `LoginService`

Resolved to 1 target by exact name match:
- `auth::service::LoginService` (class) at `src/service.rs:12`  (repo: auth-service)

Found 3 reference(s) across all relationship types (repo: auth-service) — 1 in tests, counted but not listed (`include_tests` lists them):

## Calls (function/method invocations) (3)

- **`signup`** (function) at `src/handlers.rs:88` — `(form: SignupForm)`
- **`login`** (function) at `src/handlers.rs:120` — `(form: LoginForm)`
- +1 in tests (`include_tests` lists them)
```

In the CLI table the Target column is labeled only for genuine cross-repo references (a caller in repo A referencing a target in repo B); the Caller column is always labeled when a repository is known.

#### `knot explore` — File Structure Inspection
```bash
knot explore "src/services/auth.ts" --repo my-app
```
List all classes, methods, functions in a file with signatures and documentation. An absolute path under the local checkout works too, also when `KNOT_REPO_PATH` or the path goes through a symlink, and also for a path that does not exist on disk (an absolute glob for `knot files` / `list_files`, a file deleted since it was indexed), resolved against the current directory when `KNOT_REPO_PATH` is unset, and only then: a path outside the checkout it names matches nothing, wherever the command is run from; the root itself, `.` or its absolute path, restricts neither `knot files` nor `knot search --path`. A path matching no indexed file lists the indexed files ending with it, and one that several repositories in scope hold lists those (`ambiguous_path_candidates`).

#### `knot deps` — Repository Dependency Graph
```bash
knot deps my-app --depth 2           # Show forward dependencies (transitive)
knot deps my-app --reverse           # Show who depends on this repo
```
Visualize auto-discovered dependencies between indexed repositories with transitive resolution up to 3 levels deep. A transitive dependency is nested under the repository it comes through (`+-- cdp-browser-lite` / `|   +-- cdp-lite`), and the JSON gives each repository its `depth` and the repository it is reached `via` (`null` when direct). The edges follow the build manifests: a dependency removed from a repository's manifest leaves `knot deps` at that repository's next indexing run, incremental or `--clean`, and so do the edges of its consumers when its own manifest is deleted, gitignored or renamed. A Maven or Gradle dependency only matches Maven and Gradle projects, by its whole `groupId:artifactId`, a Cargo one only crates. A dependency renamed with `package = "…"` in `Cargo.toml` or declared as an `npm:` alias in `package.json` matches the crate or the package it is really on, never one called like its alias. A dependency of some targets alone (`[target.'cfg(unix)'.dependencies]`) or an optional one (`optionalDependencies`) counts as any other, and a Maven one may name the group of its project (`${project.groupId}`). One that only manifests under a directory such as `test`, `fixtures` or `examples` declare is no dependency of the repository, unless the repository has no other manifest: the JSON leaves it out, a line after the tree names it (`Only its tests, fixtures and examples declare a build dependency on: …`), and the calls made from there are still linked. The MCP `list_repo_dependencies` tool clamps `max_depth` into 1–10, negative values included, and says so in its answer.

#### `knot repos` — List Indexed Repositories
```bash
knot repos                          # Table with REPO / BUILD SYSTEM / LANGUAGE / FILES / ENTITIES
knot repos --filter app             # Case-insensitive name filter (substring match)
knot repos --output json            # Machine-readable list
knot repos --output markdown        # GFM table for chat UIs
```
Show the status of every repository currently indexed in the graph database — useful for orientation, sanity-checking that an indexing run completed, and discovering which languages and build systems are present across the workspace. Use `--filter` to quickly locate a specific repository when working with multiple indexed codebases.

**Repository Scope Selection:**
Both the CLI `--repo/-r` flag and MCP `repo_name` parameter support:
- Single repository name: `--repo my-app`
- Comma-separated list: `--repo "repo-a,repo-b"` (MCP also accepts `["repo-a", "repo-b"]`, and its tool schemas declare `repo_name` as a name or an array of names, so a client validating arguments against them accepts the array; an empty array, a value without any name (`""`, `[" "]`) or one of another type is an error, never a search of every repository, and so is a filter, `path`, `kinds`, `method` or `filter`, that is no string)
- Sentinel: `--repo all` or `--repo "*"` (searches every indexed repository)

*Note:* Multi-repo scope applies a global `max_results` limit across the union. Increase `--max-results` (range 1-100, enforced; larger values are clamped and a note is printed — over MCP, an integral float such as `1000.0` and an integer beyond the 64-bit signed range count as requests like any other, for `max_targets` and `max_depth` too — no pagination, narrow with `--kinds`/`--path`/`--repo` or refine the query instead) when searching across multiple repositories.

**For detailed CLI usage guide**, see [`.knot-agent.md`](.knot-agent.md) — a machine-readable skill that teaches LLMs how to use knot CLI for autonomous code analysis.

### Indexing a Codebase

#### Incremental Indexing (Default)

```bash
# First run: indexes all files
knot-indexer --repo-path /path/to/your/repo --neo4j-password secret

# Subsequent runs: only re-indexes changed files (fast!)
knot-indexer --repo-path /path/to/your/repo --neo4j-password secret

# NEW: Real-time Watch mode
knot-indexer --watch --repo-path /path/to/your/repo --neo4j-password secret
```

**How it works:**
- Tracks file content via SHA-256 hashes in `.knot/index_state.json`
- Stores the downloaded `fastembed` model in `.knot/fastembed_cache/` to keep the workspace clean, or in `KNOT_FASTEMBED_CACHE_DIR` (a leading `~/` is the home directory, in a `.env` file too). A download that is cut off is tried again three times, and goes on where it stopped, in a later run too
- Automatically detects: modified, added, and deleted files — deleting every supported file removes them all from the index too
- Only re-embeds changed files; a modified file's previous entities are deleted first, so an entity that moved or was removed never lingers as a duplicate
- Links unchanged files as a full run would: when a declaration was added, removed or given another signature, or a type other supertypes, the unchanged files mentioning its name are parsed again (never embedded) and the edges that differ are created or deleted. So are those with a value named after a type (`disk` for `Disk`) when it is added, removed or given another supertype, a trait in Rust. A caller indexed before its callee, or a class before its superclass, is linked by the run that adds it, and editing a signature keeps its callers. A run that only edits function bodies reads no other file. This covers the files of the repository: those of another one are bound again when that repository is re-indexed, so index a library before its consumers
- Preserves graph relationships to unchanged files: edges from unchanged files (or other repositories) into a modified file are re-pointed at its re-indexed entities (same file, FQN, kind and signature, and the same order when several share them, as the methods of two objects may). An edge of another repository also stays on an entity whose signature was edited, when its parameter types are the same or when it had no overload before nor after the edit. When the file no longer declares the entity, they follow it to the file it moved to, as when a class is extracted into its own file, whichever of the two files is saved first; a JavaScript or TypeScript homonym that another module already declared is never taken for it
- Keeps an edge of another repository whose target is declared nowhere any more aside (a `LOST_EDGE` to a `:MissingEntity` node, which no query lists) instead of dropping it: a file deleted then restored, or a class cut in one run and pasted in a later one, gets its callers back in the repositories depending on it too. Re-indexing the caller settles its references anew
- Keeps the edges other repositories hold into a repository indexed in full (`--clean`, or no state on disk): the run deletes every entity of the repository, and the consumers are not re-indexed, so their `CALLS` into it are captured before the wipe and re-pointed at the re-indexed entities in the same way (same FQN, kind and signature, following a class moved to another file). An edge into an entity the repository no longer declares is kept aside in the same way; a run failing after the wipe loses the captured edges
- Follows a file moved to another path (a deletion plus an addition): edges from unchanged files into it are re-pointed at the entity with the same FQN, kind and signature in a file the run indexed, as for a C file moved to another directory or a Kotlin file moved within its package
- Re-indexes an unchanged file when a file it was built from changed: the state file records, for each file whose endpoint paths use constants of other files, the files they were looked up in, so a route follows an edit or a deletion of its constants file. A type or a constant that is not in the directory of its package is recorded by its name too, so a file that declares it later, where there was none or in a nearer module, re-indexes the route. A `.csproj` likewise records the `Directory.Packages.props` paths its Central Package Management lookup looked at, so its versions follow an edit, addition or deletion of any of them, and a Gradle build file the `gradle.properties` files and the version catalog it takes something from
- Skips a source file whose syntax is nested deeper than 3,000 levels (generated code, an expression in thousands of parentheses) with a warning: the rest of the repository is indexed instead of the run aborting on a stack overflow. Length is no limit within the size cap: a generated table of 80,000 elements is indexed, while a file over 500 KiB is left out whatever it holds
- Shortens a name longer than the indexes of Neo4j hold (a paragraph written as a Markdown heading, generated code, a route whose constants each double the one before), with one warning for each file that has some: an identifier of more than 2,000 bytes, or a longer qualified name that does not fit with that of its repository, is indexed, and found by what refers to it, under the beginning of its name and a hash of the whole, which tells it from others beginning alike
- Skips a supported file it cannot read (permissions) with a warning, as a `--clean` run does: the other changes are indexed, the file's entities are removed, and it is indexed again once readable. While it stays unreadable, the state file remembers it, so a run with nothing else to index reports "No files changed"
- Indexes every file again, with a warning, when the databases are not those the state file on disk describes: Neo4j has no `:Repository` node for the repository, the last run wrote to another Qdrant collection (`KNOT_QDRANT_COLLECTION`), or the collection holds no vector of a repository the graph holds. Databases emptied or replaced since the last run no longer leave an incremental run with nothing to index
- Runs one at a time in a directory: a run started while another one goes on (another terminal, a scheduled job, `--watch`) logs `Another run is indexing …: waiting for it to end`, waits, and then indexes what the other left, or everything with `--clean`. The lock, on `.knot/index.lock`, goes with the process, however it ends. Where files cannot be locked, the run says so and goes on. Two directories indexed under one repository name do not wait for one another: do not index them at the same time
- Deletes the state file before a run wipes the repository from the databases (`--clean`, or a full index): if that run fails, the next one indexes every file instead of trusting the old state
- Records the repository name in the state file: a directory indexed under several `--repo-name` values keeps one state file, so a run under another name than the last one indexes every file (a state file written by an earlier version carries no name and is trusted)
- Follows `.gitignore` and `.ignore` files whether or not the tree has a `.git` directory: a release tarball, a `git archive` export or a Docker context leaves out the same files as the repository. Only those of the tree count, from the root of its git work tree down when it has one: none of the directories above it, such as a `~/.ignore` kept for ripgrep
- Reads regular files only: symlinks are never followed, so a link to a file outside the repository is never indexed, and knot's own `.knot/` directories are always skipped, `--include-config-files` included. The files read besides those indexed — route constants of other files, application configuration for HTTP clients, the `Directory.Packages.props` of a `.csproj`, the `gradle.properties` and the version catalog of a Gradle build file, the `Cargo.toml` files of Rust crate discovery, the `Chart.yaml` naming a Helm chart (looked for up to the repository root, never above it) — are taken from the same discovery, so nothing from a gitignored file or through a symlink reaches the index (a linked or gitignored props file counts as absent), and links back to an ancestor directory cannot stall a run. Crate discovery lists the repository once per run, not once per Rust file
- Resolves the edges of a re-indexed file into unchanged ones as a full run does: JavaScript references to HTML ids and CSS classes, `this.m()` calls bound to a method inherited through ancestors the run did not re-index (their `EXTENDS` edges are read from the graph), method references (`app.use(this.handler)`) and bare calls to imported names, whose targets keep the kind read from the graph, Python `ClassName()` calls redirected to the `__init__` of a class of an unchanged file, and calls to overloads an unchanged file declares, told apart by arity (file, FQN and signature of the unchanged entities are read from the graph)
- Records the hash of each file as the parser read it, without reading it again: a file edited during a run is re-indexed by the next one, and a file deleted during a run is removed by the next one instead of failing the run
- Treats an unreadable state file (truncated, corrupt) like a missing one: the run logs a warning and indexes every file. The state file is written to a temporary file renamed over the old one, so an interrupted save leaves the previous state
- Watch mode (`--watch`) also follows directories: one moved out of the repository, deleted or renamed leaves the index, and one moved in is indexed. File reads and directory listings never trigger a run, including those of the runs themselves, and a change saved during a run is handled after it — the initial run included, since the watcher starts before it. Each run reads the `Directory.Packages.props` files anew: nothing read by an earlier run of the process is reused. A save of an `application*` / `bootstrap*` configuration file the HTTP links are computed from starts a run too, configuration files indexed or not. A directory that cannot be read (a container's data volume) is skipped with a warning, every other one staying watched
- Processes entities in memory-efficient 512-entity chunks

**Performance:**
- **Initial index (3800 files)**: ~60 minutes on standard hardware
- **Incremental update (3 files changed)**: ~5-10 seconds
- **Memory usage**: a peak of about 0.7 GB with the default model, 1.3 GB with BGE-base

#### Full Re-Index (Clean Mode)

```bash
# Force complete re-index (deletes all existing data)
knot-indexer --clean --repo-path /path/to/your/repo --neo4j-password secret
```

Use `--clean` when:
- You want to rebuild the entire index from scratch (a repository with no supported file left is emptied too)
- You've changed Tree-sitter queries or embedding models
- Troubleshooting indexing issues

> **Upgrade note (v1.5.1):** File paths are now persisted as **repo-relative**
> paths with POSIX separators (e.g. `src/pipeline/embed.rs`). Upgrading from
> v1.4.x triggers an automatic full re-index on first run — the on-disk
> `.knot/index_state.json` carries a version field that the loader rejects
> when stale, and `knot-indexer` then wipes the repo from both databases
> before rebuilding. No manual steps required. Entity UUIDs become
> machine-independent in the process: the same repo indexed from different
> checkout locations now produces identical UUIDs.

Each entity's UUID (also its Qdrant point id) is derived from its
repository name, file path, FQN and start line. Repository names and file
paths may contain `:`: such an entity's parts are length-prefixed before
hashing, so repository `a` with file `x:f.c` and repository `a:x` with file
`f.c` never share an entity, and indexing or cleaning one never touches the
other's. Every other entity keeps the UUID it always had.

### Indexing Progress

The indexer emits `[Progress]` log lines for each stage of the run: parsing,
entities (embedded and written to both databases) and relationships. Each
line starts with the stage and its own percentage, from `0%` to `100%`, with a
text bar. `ProgressTracker::snapshot()` also reports an overall percentage
(`percent_complete`), **monotonically non-decreasing**, that reaches `100%`
only once the run genuinely terminates.

> **Upgrade note (v1.6.2):** The percentage now spans the entire pipeline via
> weighted bands. Previously it measured only file reading and saturated at
> `100%` within seconds of starting, then froze for minutes while embedding
> and ingestion were still running. See
> [`docs/specs/indexing_progress_accuracy_plan.md`](docs/specs/indexing_progress_accuracy_plan.md)
> for the full design.

A run of 168 files and 1,573 entities:

```
[Progress] [my-repo] parsing ██████████ 100.0% — files 168/168, 1573 entities extracted
[Progress] [my-repo] entities ░░░░░░░░░░ 4.1% — 64/1573 (batch #1)
…
[Progress] [my-repo] entities █████████░ 97.6% — 1536/1573 (batch #24)
[Progress] [my-repo] entities ██████████ 100.0% — 1573/1573 (batch #25)
[Progress] [my-repo] relationships ░░░░░░░░░░ 0.0% — resolving references…
[Progress] [my-repo] relationships ██████░░░░ 68.1% — 1540/2261 (REFERENCES)
[Progress] [my-repo] relationships ██████████ 100.0% — 2261/2261 (REFERENCES)
[Progress] [my-repo] complete ██████████ 100.0% — files 168/168, entities 1573/1573, relationships 2261/2261
```

- **parsing**: one line once every file is parsed and the entities are counted.
- **entities**: one line per batch, once both Qdrant and Neo4j hold it, so
  `1573/1573` means every entity is written. Batches are written concurrently
  (`KNOT_INGEST_CONCURRENCY`, default 4, at least 1, at most
  2305843009213693951), so batch numbers can appear out of order. A batch size
  or concurrency out of range stops the run at startup, naming the option.
- **relationships**: the edges are counted before the first is written, then
  created in chunks of 5,000 per `UNWIND` query (one type per chunk); a line
  follows each chunk, naming its type.
- **complete**: the last line, with every counter.

The lines are logged under their own tracing target,
`knot::pipeline::progress` (`knot::pipeline::progress::PROGRESS_TARGET`), so a
consumer can pick them out without parsing their text. The per-batch write
details (`Ingesting batch of N entities…`, `Upserted N vectors into Qdrant`,
`Upserted N entity nodes into Neo4j`, `Batch ingestion complete`, `Embedding N
entities…`, `Embedding complete — N vectors produced`) are logged at DEBUG:
`RUST_LOG=info,knot=debug` brings them back.

> **Upgrade note (v1.24.2):** The `[Progress]` lines changed format (stage
> first, per-stage percentage, text bar) and the line printed when parsing and
> ingestion ended (`90.0% — … resolving references...`) is now the
> `relationships … 0.0% — resolving references…` line. Anything parsing the
> old text must follow; prefer the tracing target or the `IndexingProgress`
> fields.

#### Stage percentage (`stage_percent`)

| `stage` | `stage_percent` |
|---|---|
| `Idle` / `Discovering` / `Classifying` / `CleaningStaleData` | `0%` |
| `Parsing` | `parsed_files / total_files` |
| `Ingesting` (from the moment every file is parsed) | `entities_ingested / total_entities` |
| `ResolvingReferences` | `relationships_created / total_relationships` (`0%` until they are counted) |
| `Completed` | `100%` |
| `Failed` | the last stage whose total was known |

A stage with nothing to do (`0` entities, `0` relationships) is at `100%`.

#### Band table (`percent_complete`)

| Phase | Band | Driver |
|---|---|---|
| `Idle` / `Discovering` / `Classifying` / `CleaningStaleData` | `0%` | — |
| Parsing | `0% → 10%` | `parsed_files / total_files` |
| Embedding + Ingestion | `10% → 90%` | `entities_ingested / total_entities` |
| `ResolvingReferences` | `95%` | fixed (`stage_percent` follows the relationships) |
| `Completed` | `100%` | forced |
| `Failed` | last computed value | frozen |

The overall percentage is not printed in the log lines; `percent_complete`
holds it for API consumers (knot-server exposes it and checks that it never
decreases).

#### Library API (knot-server integration)

Callers that need to observe progress programmatically can use the `ProgressTracker`:

```rust
use std::sync::Arc;
use knot::pipeline::{ProgressTracker, run_indexing_pipeline_with_progress};

let progress = Arc::new(ProgressTracker::new());
let progress_clone = Arc::clone(&progress);

// Poll snapshot() from another task while the pipeline runs
tokio::spawn(async move {
    loop {
        let snap = progress_clone.snapshot();
        println!(
            "{:.1}% ({:?} {:.1}%) — files {}/{}, entities {}/{}, relationships {}/{}",
            snap.percent_complete,
            snap.stage,
            snap.stage_percent,
            snap.parsed_files,
            snap.total_files,
            snap.entities_ingested,
            snap.total_entities,
            snap.relationships_created,
            snap.total_relationships
        );
        if snap.stage == IndexingStage::Completed || snap.stage == IndexingStage::Failed {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
});

run_indexing_pipeline_with_progress(&cfg, &vdb, &gdb, &mut state, progress).await?;
```

The `snapshot()` method is thread-safe (read-only locks + atomic loads) and returns a
`IndexingProgress` struct that serializes directly to JSON for REST endpoints.
`IndexingProgress` implements `Default`, so a struct literal (in tests, say) can end
with `..Default::default()` and keep compiling when fields are added.

### Running E2E Integration Tests

To ensure indexer stability, run the E2E integration test suite:

```bash
# Run all language E2E tests (TypeScript, Java, JavaScript, Web, Kotlin, Rust, ...)
./tests/run_all_e2e_fast.sh

# Run only Kotlin E2E tests
./tests/run_kotlin_e2e.sh

# Run only Rust E2E tests
./tests/run_rust_e2e.sh

# Run only C# E2E tests
./tests/run_csharp_e2e.sh

# Run only Varnish E2E tests
./tests/run_varnish_e2e.sh

# Run only the index lifecycle tests (symlinks, .knot/, failed --clean,
# deleted files, two names on one directory, deep --path globs, files
# changed during a run, corrupt state file, --watch over directories,
# paths under a symlinked KNOT_REPO_PATH, unreadable source files, edits
# saved during the initial --watch run, no read of gitignored or linked
# files beyond discovery, one Rust crate discovery per run, a Qdrant
# collection switched or lost, a model download cut off or behind a private
# CA; with `strace` installed, Test 17 also counts the run's directory reads)
./tests/run_index_lifecycle_e2e.sh

# Static checks on the E2E scripts (no database needed; part of `make check`)
./tests/lint_e2e_scripts.sh
```

By default `run_all_e2e_fast.sh` starts Neo4j and Qdrant with
`tests/docker-compose.e2e.yml`, builds the three binaries once and removes the
containers at the end. It runs several suites at a time, each in a lane with
databases and a share of the CPUs of its own, and prints one line per suite; the
output of each is in `tests/.e2e_logs/`. The number of lanes is half that of the
CPUs, at most 6 and no more than fit in the free memory (2.5 GB each);
`KNOT_E2E_JOBS=2` sets another one, and `KNOT_E2E_JOBS=1` runs the suites one
after another. Graph assertions query Neo4j over its HTTP API with
`curl` and `jq`; no suite needs `cypher-shell` or `docker exec`.

**Several runs on one machine.** Each checkout has its own databases: a Compose
project named after its path, on free ports picked for each run
(`tests/lib/e2e_db.sh`). Runs of several checkouts, knot-server's suites and
your own databases do not touch each other. Within one checkout, a second run
stops with an error while the first is in progress.

`./tests/e2e_db.sh up` starts the databases by hand and prints their addresses
as `export` lines; `./tests/e2e_db.sh down` removes them. A plain
`docker compose -f tests/docker-compose.e2e.yml up` stops with an error: the
project name and the ports come from these scripts. A suite that fails may
leave its containers up for inspection: `docker ps --filter name=knot-e2e`
lists those of every checkout.

**Pre-built binaries.** `KNOT_SKIP_BUILD=1` tests the binaries already in
`target/release/` and no suite invokes `cargo`; `KNOT_BIN_DIR=/path/to/bin`
tests the binaries in another directory (for example ones built with
`--features ort-load-dynamic`). The suites run them through
`tests/lib/knot_bins.sh`.

**Databases that are already up.** With `KNOT_E2E_EXTERNAL_DB=1` the
orchestrator and every suite use databases they do not manage (CI service
containers, a sandbox, another host forwarded to the e2e ports), run one after
another and run no Docker command. Start from empty databases; they are left running.

| Service | Address | Variable for another port | Credentials |
|---------|---------|---------------------------|-------------|
| Neo4j Bolt | `bolt://localhost:17687` | `KNOT_E2E_NEO4J_BOLT_PORT` | `neo4j` / `e2e_test_password` |
| Neo4j HTTP | `http://localhost:17474` | `KNOT_E2E_NEO4J_HTTP_PORT` | same |
| Qdrant REST | `http://localhost:16333` | `KNOT_E2E_QDRANT_REST_PORT` | none |
| Qdrant gRPC | `http://localhost:16334` | `KNOT_E2E_QDRANT_GRPC_PORT` | none |

```bash
KNOT_E2E_EXTERNAL_DB=1 KNOT_SKIP_BUILD=1 ./tests/run_all_e2e_fast.sh

# A single suite against the same databases
KNOT_E2E_EXTERNAL_DB=1 ./tests/run_rust_e2e.sh
```

The suites always connect to `localhost`: forward the ports when the databases
run elsewhere. Each suite indexes its fixtures from scratch, so it can run
again after the databases are emptied. Do not share them with a run of
knot-server's suites, which have the same default addresses and empty the
databases they use.

See `tests/KOTLIN_E2E_TESTS.md` for detailed coverage and troubleshooting.

### Using the MCP Server

The MCP server exposes seven tools to any compatible AI client (built on `rust-mcp-sdk 1.1.1` implementing MCP protocol `2025-11-25` with full tool annotations). A request it does not implement, such as the `server/discover` that the Antigravity CLI (agy) sends before `initialize`, gets a JSON-RPC `-32601` error, and the handshake continues on the same connection:

**Embedding the tool surface:** library consumers can serve the same seven tools
from their own transport (e.g. an HTTP `/mcp` endpoint) without going through
the stdio server. `KnotMcpHandler::tools()` returns the canonical tool table
(no state or database connection required), and
`KnotMcpHandler::dispatch(params)` executes a `tools/call` without needing an
`Arc<dyn McpServer>` runtime handle. The stdio `ServerHandler` methods delegate
to these two entry points, so every surface stays identical by construction.

#### Tool 1: `search_hybrid_context` 
**Find code by meaning or keywords**

```
Query: "How is user authentication implemented?"
Result: All auth-related code, signatures, docstrings, and dependencies
```

**Capabilities:**
- Semantic search by functionality (vector embeddings)
- Global multi-repository search by default (`repo_name: "all"`)
- Class/method/function name lookup
- Docstring and inline comment search
- Architectural pattern discovery
- Full dependency context

**Search ranking contract (kind-aware re-rank, query-time only):**

1. **Definition channel** — alongside the plain cosine scan, a second
   bounded Qdrant pass excluding all non-code kinds guarantees code
   definitions enter the candidate pool even on documentation-heavy
   repositories (a prose-saturated cosine window once left the
   entry-point signal dead). An explicit documentation-scoped search
   (`kinds=markdown_section`, …) never sees the code channel.
2. **Recall channels in one pool** — cosine hits, the definition channel,
   the name/token probe (identifiers the query literally names, spelled as
   it writes them, or a plain word among its first five) and the
   caller-recall bridge (callers of the top semantic roots — seeded from
   the *union* of channels, depth 1 + depth 2 in the call graph) all
   merge into one deduplicated pool before ranking.
3. **Kinds** — callables outrank type declarations, which outrank prose
   and config/build/infra; test paths carry an additional penalty. A
   neutral kind (`constant`, …) whose graph node orchestrates ≥ 2
   outgoing CALLS edges earns a boost: a TypeScript MCP tool is
   `export const x = defineTool({...})`, and behavior is not the
   wiring's kind. Prose/config/test never take structural boosts.
4. **Entry-point signal** — how many of the top semantic roots a
   candidate calls, directly or through one helper, attributed to the
   caller covering a *strictly greater* root set with the full
   entry-point signature (≥ 2 distinct roots).
5. **Name-prefix contract is definition-only** — a query matching an
   entity's *name* keeps leading slots only for definition kinds; prose,
   config/build and k8s/helm prefix hits are demoted into the pool and
   ranked on their own cosine (documentation-only topics with no
   competing definition still surface their best section). Test paths
   keep their slot but stay penalized inside the re-rank.
6. **Determinism** — ties break on `(file_path, start_line, uuid)`, also
   when more results tie than are read; the
   CLI (`knot search`) and the MCP tool share the same core
   (`run_search_hybrid_context`).

Live-index verification of the reported recall regression set runs via the
opt-in harness `tests/run_rank_recall_live.sh` (requires indexed
repositories; skipped otherwise).

**Relationship summary per result (same edges as `find_callers`):** each
result is annotated from the graph edges of *its own* entity (looked up by
UUID, never by bare name), so the summary always agrees with `find_callers`
on that entity's fully qualified name:

- **Called by: N** — direct `CALLS` edges into the entity. Same-named
  methods in other classes or modules never contribute (a private
  `computeValue` in two classes keeps two separate caller sets).
- **Called via dispatch: N** — callers reaching the entity only through
  dynamic dispatch, i.e. the **Dispatched calls** group of `find_callers`
  (an interface method called only through its implementation shows
  `Called via dispatch: 1`, not phantom direct callers).
- **Calls** — the callees, qualified with their owning type or module
  (`StandardAdjuster.computeValue`, `GraphDb::connect`), deduplicated.
- **Subclasses / Implementers / Type Usage** — as before.

#### Tool 2: `find_callers`
**Find who calls a specific function**

```
Query: "Find callers of getCurrentTimeInSeconds"
Result: All code that invokes this function + file locations
```

Each caller entry, target group header, and resolved target carries its repository as `(repo: <name>)`, so results remain attributable under multi-repo scopes (`repo_name: "all"` or a comma list). The raw JSON (`--output json`) mirrors this with `repo_name` (referencing entity) and `target_repo_name` (referenced entity) fields on every row, plus `repo_name` on each `resolution.targets[]` entry.

**Advanced: Search by Signature**
```bash
# Find by full signature (Java)
echo '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"find_callers","arguments":{"entity_name":"registerUser(String"}}}' | knot-mcp

# Find by parameter type (Kotlin)
echo '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"find_callers","arguments":{"entity_name":"findById(Int"}}}' | knot-mcp

# Find by type annotation (TypeScript)
echo '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"find_callers","arguments":{"entity_name":"(EventData"}}}' | knot-mcp

# Find by C# interface method (surfaces implementations + call sites)
echo '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"find_callers","arguments":{"entity_name":"FindByIdAsync"}}}' | knot-mcp
```

**Use Cases:**
- **Dead Code Detection**: Zero callers = unused code
- **Impact Analysis**: "What breaks if I modify this?"
- **Refactoring Safety**: Find all references before removing
- **Override Discovery (JVM + C#)**: For Java/Kotlin/Groovy/C# methods, results include an
  **Overridden by** group (implementations/overrides in subtypes) and an
  **Overrides** group (the supertype methods a method implements/overrides). These
  are backed by real `OVERRIDES` edges built at index time and resolved
  transitively at query time, so querying an interface/superclass method surfaces
  every implementation, and querying an implementation surfaces the declaration it
  overrides. Overloads are told apart: an override links only to the same-named
  declaration whose arity and parameter types match (`update(List, boolean)` never
  claims to override `update(List)`); type variables match concrete types
  (`put(T)` ← `put(Setting)`), the most specific overload wins when several fit,
  and Groovy default parameters count for every arity they generate. Methods
  without a readable signature fall back to name-only matching. A supertype
  declared by a library counts when the library is indexed and the repository
  depends on it; index the library first. An incremental
  run that re-indexes a subtype alone links it to its unchanged supertypes read
  back from the graph; a supertype re-indexed alone keeps the edges from its
  unchanged subtypes, but a method newly added to it gains them only once those
  subtypes are re-indexed (or with `--clean`).
- **Dynamic Dispatch (JVM + C#)**: a **Dispatched calls** group lists the callers
  whose `CALLS` edge is bound to a method related to the target through
  `OVERRIDES` — calls on the interface when you query the implementation, and
  calls on a concrete implementation when you query the interface. Each row names
  the method the call is statically bound to (`### Target:` / the table's Target
  column). Both legs of the traversal are directed, so callers of a *sibling*
  implementation never leak in.

**Truncation & completeness:** the queried name is first resolved to concrete
targets, capped at 25 by default (hard ceiling 500). When more targets match, the
response states it explicitly and quantified:

```
> **Truncated** — 112 targets matched; showing the first 25 by FQN.

> **Counts below are partial** — they cover only the 25 of 112 targets shown.
> Re-run with a fully qualified name, or raise `max_targets`, for the complete set.
```

The relationship buckets (`Calls`, `Extends`, `Implements`, `References`) are
complete for the resolved targets — there is no per-bucket cap — so the partial
counts caveat tells you exactly what to do next: pass a fully qualified name to
disambiguate homonyms, or raise `max_targets` (MCP parameter, default `25`,
maximum `500`; CLI `--max-targets`) to opt into the full impact set.

The same shown-vs-total contract applies to `search_hybrid_context`: each
relationship summary is one line, and when it lists fewer samples than the
reported count it ends with `… +N more` instead of implying the sample is the
complete set:

```
**Called by:** 21 location(s), 4 in tests: handle (same file), checkout in orders.ts, … +15 more
```

Search answers are kept compact for LLM agents (issue #50): a sample in the
result's own file reads `name (same file)`, other samples show the file name
only (the full path is one `find_callers` away); callers and usages in test code
stay in the count but are reported as `N in tests` and listed only with
`include_tests: true` (CLI `--include-tests`); `Calls:` lists are capped at 8
items plus `+N more`; signatures print on one line and empty ones (`()`) are
omitted; documentation keeps its first paragraph without `@param`/`@return`
tags; and a result declared in a file already shown says `File: same as
\`<earlier result>\``. Pass `detail: "brief"` (CLI `--detail brief`) for one
line per result — `name (kind) — file:line — called by N, calls M` — then
expand the hit you need with `find_callers`, `explore_file` or a `full` search.
On the reference sample (8 queries over 4 repositories) `full` answers are 28%
shorter than in v1.12 and `brief` answers 82% shorter.

#### Tool 3: `explore_file`
**Understand file structure**

```
Query: "What's in BrowserService.ts?"
Result: All classes, methods, constants, and functions with signatures and docs, plus compact markup summaries
```

#### Tool 4: `list_repositories`
**Discover indexed codebases**

```
Query: "What codebases are indexed?"
Result: Markdown table of all indexed repos with entity/file counts, language, and build system
```

#### Tool 4b: `list_files`
**Enumerate a repository's files**

```
Query: path = "src/hooks", repo = "my-app"
Result: Ordered table of the files under src/hooks with their entity counts
```

`search_hybrid_context` shares the same `path` parameter to scope results
to that subtree.

#### Tool 4c: `list_endpoints`
**Catalogue the HTTP endpoints a service serves (Java/Kotlin: JAX-RS, Spring MVC)**

```
Query: method = "GET", path = "/api/owners/42", repo = "my-service"
Result: Found 1 endpoint(s) (repo: my-service):
        | GET | /api/owners/{ownerId} | OwnerController.showOwner | src/.../OwnerController.java:41 |
```

#### Tool 5: `list_repo_dependencies`
**Traverse cross-repository dependency graphs**

```
Query: "What repositories depend on auth-lib?"
Result: Repositories declaring build dependencies (pom.xml, build.gradle, build.gradle.kts, Cargo.toml, package.json, NuGet)
```

Indexing **either** side of a relationship creates the `DEPENDS_ON` edge,
also when no file changed (the run reads the identity and the declared
dependencies from the graph): index a library after its consumers and they
are linked retroactively (reverse sweep). A dependency on any module of a
repository links to it (a Maven module, a Gradle subproject, a member of an
npm or Cargo workspace, any NuGet package), except fixtures, examples and
nested private npm packages. What only the manifests of tests, fixtures and
examples declare is no dependency of the repository: a line after the tree names
it. An empty lookup is explained explicitly with a three-way
classification — declared-but-unindexed dependencies are listed by name
(uncapped), but a dependency that *resolves* to an indexed repository
without an edge yet is reported as a stale graph with a re-index hint
instead of being falsely called "not indexed"; the reverse direction names
consumers that declare the repo without an edge — never a bare
"No dependencies found." Re-indexing a consumer also removes the edges its
manifests no longer declare.

---

## 🔗 MCP Client Configuration

### Supported Clients

knot works with any MCP-compatible AI client:
- ✅ **Claude Desktop** (Anthropic)
- ✅ **Gemini CLI** (Google)
- ✅ **ChatGPT CLI / GPT** (OpenAI)
- ✅ **Cursor** (AI IDE)
- ✅ **Any standard MCP client**

### Configuration Examples

#### Claude Desktop

Add to `claude_desktop_config.json`:

```json
{
  "mcpServers": {
    "knot": {
      "command": "/absolute/path/to/knot/target/release/knot-mcp",
      "env": {
        "KNOT_REPO_PATH": "/path/to/indexed/repo",
        "KNOT_QDRANT_URL": "http://localhost:6334",
        "KNOT_NEO4J_URI": "bolt://localhost:7687",
        "KNOT_NEO4J_USER": "neo4j",
        "KNOT_NEO4J_PASSWORD": "your-password"
      }
    }
  }
}
```

#### Gemini CLI

```bash
{
  "mcpServers": {
    "knot": {
      "command": "/absolute/path/to/knot/target/release/knot-mcp",
      "env": {
        "KNOT_REPO_PATH": "/path/to/indexed/repo",
        "KNOT_QDRANT_URL": "http://localhost:6334",
        "KNOT_NEO4J_URI": "bolt://localhost:7687",
        "KNOT_NEO4J_USER": "neo4j",
        "KNOT_NEO4J_PASSWORD": "your-password"
      }
    }
  }
}
```

#### ChatGPT / GPT CLI

Similar JSON configuration in your client's MCP configuration file.

---

## ⚙️ Configuration Reference

All options can be set via CLI flags, environment variables, or a `~/.config/knot/.env` file.
Priority (highest to lowest): CLI flags > environment variables > `.env` file.

| Env Variable               | CLI Flag                   | Default                     | Description                                              |
|----------------------------|----------------------------|-----------------------------|----------------------------------------------------------|
| `KNOT_REPO_PATH`           | `--repo-path`              | *(required)*                | Root directory of the repository to index; `knot-indexer` stops with an error when it does not exist or is not a directory |
| `KNOT_REPO_NAME`           | `--repo-name`              | *(auto-detected)*           | Repository name for multi-repo isolation (auto-detected from last path component) |
| `KNOT_QDRANT_URL`          | `--qdrant-url`             | `http://localhost:6334`     | Qdrant server URL                                        |
| `KNOT_QDRANT_COLLECTION`   | `--qdrant-collection`      | `knot_entities`             | Qdrant collection name                                   |
| `KNOT_NEO4J_URI`           | `--neo4j-uri`              | `bolt://localhost:7687`     | Neo4j Bolt URI                                           |
| `KNOT_NEO4J_USER`          | `--neo4j-user`             | `neo4j`                     | Neo4j username                                           |
| `KNOT_NEO4J_PASSWORD`      | `--neo4j-password`         | *(required)*                | Neo4j password                                           |
| `KNOT_EMBED_MODEL`         | `--embed-model`            | `AllMiniLML6V2`             | Embedding model (`AllMiniLML6V2` (default) or the opt-in `BGEBaseENV15`) |
| `KNOT_EMBED_DIM`           | `--embed-dim`              | *(derived)*                 | **Deprecated (hidden):** the dimension is derived from the model. A value that agrees warns; one that contradicts aborts. |
| `KNOT_BATCH_SIZE`          | `--batch-size`             | `128`                       | Entities per batch (at least 1, at most 576460752303423487). The model runs at most 16 of them at a time |
| `KNOT_INGEST_CONCURRENCY`  | `--ingest-concurrency`     | `4`                         | Batches written to Qdrant + Neo4j at a time (at least 1, at most 2305843009213693951) |
| `KNOT_RAYON_THREADS`       | `--rayon-threads`          | *(logical CPUs − 1, at least 2)* | Threads of the parsing pool, and files parsed at a time (at least 1, at most 65535, what a Rayon pool runs on 64-bit targets) |
| `KNOT_CLEAN`               | `--clean`                  | `false`                     | Force full re-index (delete all existing data)           |
| `KNOT_CUSTOM_CA_CERTS`     | `--custom-ca-certs`       | *(none)*                    | Path to CA certificate bundle for corporate SSL proxies  |
| `KNOT_INCLUDE_CONFIG_FILES` | `--include-config-files`  | `false`                     | Include YAML/JSON/properties/K8s/Helm files in the index |
| `RUST_LOG`                 | *(env only)*              | `info` (`knot`: `error`)    | Log level: `trace`, `debug`, `info`, `warn`, `error`     |

---

## 🤖 Embedding Model Selection

`knot` supports exactly **two** embedding models, selected via `KNOT_EMBED_MODEL` or `--embed-model`. The default is chosen for backward compatibility: a `v1.10.0` user upgrading finds **zero re-index and zero configuration change** — same model, same collection, same dimension.

| Model | dim | Default? | Qdrant collection (derived) |
|---|---|---|---|
| `AllMiniLML6V2` | 384 | **yes** | `knot_entities` (unchanged since 1.0) |
| `BGEBaseENV15` (opt-in) | 768 | no | `knot_entities_bge768` (derived automatically) |

The supported set is **closed**: the whole model universe for knot is this table (`src/pipeline/embed/model.rs`), and adding a future model must be a one-row change there. The four models available in `v1.10.0` only (`BGESmallENV15`, `MultilingualE5Small`, `JinaEmbeddingsV2BaseCode`, `NomicEmbedTextV15`) were **removed on purpose** — setting one aborts startup with an error listing the two accepted names (`knot-indexer`, `knot` and `knot-mcp` all print `Error: …` and exit with code 1, as for any configuration error). The vector dimension is **derived from the model**: `KNOT_EMBED_DIM` / `--embed-dim` are hidden and deprecated (a value that agrees emits a deprecation warning; one that contradicts is a hard error because it means you believe a different model is active).

An explicit collection (`KNOT_QDRANT_COLLECTION` set by CLI, env or `.env`) always wins; when it is unset, the model's derived collection applies — BGE users could otherwise collide with a fixed-size `knot_entities` created at 384.

`search_hybrid_context` re-ranks **independently of the model's cosine scale**: each candidate pool is normalized before the boosts are applied, so switching model does not require re-tuning the ranker.

### Startup guards (model markers)

Every index run records the producing model on the repository's `:Repository` node, a run with no file changed included; that run leaves a marker naming another model as it is, since it embedded nothing. On startup, `knot` and `knot-mcp` verify that the configured model matches the collection's real vector dimension and every marked repository:

- **Dimension mismatch with the collection** — aborts with an actionable message (a collection's vector size is fixed at creation).
- **Every marked repository on another model** — aborts, naming both models.
- **Some repositories on another model** — warns and names the repositories that will not appear in semantic search. Scope-limited searches (`search_hybrid_context` with `repo`) specifically return a `note` instead of a silent empty result.
- **Legacy index without markers** — the dimension infers the model (`384 ⇒ AllMiniLML6V2`, `768 ⇒ BGEBaseENV15`); a consistent legacy index is never fail-closed and self-heals (writes the marker) on the next index run.

### Runbook: opting into BGE-base

```bash
# 1. Remove the lines KNOT_EMBED_DIM=384 and KNOT_QDRANT_COLLECTION=knot_entities
#    from ~/.config/knot/.env. The .env.example of v1.39.4 and earlier has both,
#    and they are those of the default model: the first stops every program, the
#    second keeps the collection of 384 dimensions.

# 2. Choose the model (consumers read this too):
export KNOT_EMBED_MODEL=BGEBaseENV15

# 3. Every repository needs a clean re-index; the alternative collection
#    knot_entities_bge768 is derived automatically for every run afterwards:
KNOT_REPO_PATH=/path/to/repo KNOT_REPO_NAME=my-repo knot-indexer --clean

# 4. Restart every consumer (knot-mcp servers, knot CLI users).
```

Cost and recall measurements for both models live in `docs/measurements/` (`model_cost_1_11.md`, `model_matrix_1_11.md`).

---

## 🎨 Custom Tree-sitter Queries

The built-in extraction queries (`queries/java.scm`, `queries/typescript.scm`, `queries/csharp.scm`) can be overridden without recompiling:

```bash
KNOT_CUSTOM_QUERIES_PATH=/path/to/my/queries ./target/release/knot-indexer
```

Place `java.scm`, `typescript.scm`, and/or `csharp.scm` in your custom directory. Missing files fall back to built-in defaults.

---

## 🔐 Corporate SSL / CA Certificates

In restricted corporate environments with SSL-inspecting proxies, you may need to provide a custom CA certificate bundle so that `knot` can download the embedding model from HuggingFace.

**Via environment variable:**
```bash
export KNOT_CUSTOM_CA_CERTS=/etc/ssl/certs/corporate-bundle.pem
./target/release/knot-indexer --repo-path /path/to/repo --neo4j-password secret
```

**Via CLI flag:**
```bash
./target/release/knot-indexer \
  --custom-ca-certs /etc/ssl/certs/corporate-bundle.pem \
  --repo-path /path/to/repo \
  --neo4j-password secret
```

**Via `.env` file:**
```bash
echo "KNOT_CUSTOM_CA_CERTS=/etc/ssl/certs/corporate-bundle.pem" >> ~/.config/knot/.env
./target/release/knot-indexer
```

This works for all three binaries: `knot-indexer`, `knot-mcp`, and `knot`.

knot trusts Mozilla's certificate authorities, and those of the system when the server's certificate comes from none of them. On Linux, the file you give stands for those of the system. macOS and Windows only read their own certificate store: add the CA there, and no setting is needed.

---

## 🔄 Workflow Example

**Step 1: Index a Java project**
```bash
./target/release/knot-indexer --repo-path /home/user/my-java-app --neo4j-password secret
```

**Step 2: Query via CLI (Instant search)**
```bash
./target/release/knot search "authentication logic"
./target/release/knot callers "UserService.login"
```

**Step 3: Start MCP server (For AI Agents)**
```bash
./target/release/knot-mcp
```

**Step 4: Use with Claude Desktop**
- Claude will list the read-only tool surface in its Tools menu
- Ask: "Search for all authentication logic"
- Ask: "Find who calls the login method"
- Ask: "Explore the structure of UserService.java"

### 🤖 Auto-Configuring AI Agents

**knot** includes a universal **`.prompt`** file in its root directory that automatically configures modern AI coding agents (Cursor, Cline, opencode, Claude, etc.) to use the `knot-mcp` tools correctly.

The directive explicitly instructs AI agents to prioritize:
- **`search_hybrid_context`** — for semantic code discovery (instead of `grep`)
- **`find_callers`** — for reverse dependency analysis (instead of finding references manually)
- **`explore_file`** — for file structure inspection (instead of reading line-by-line)

This ensures that when you ask an AI agent to analyze, refactor, or understand your code, it leverages the full power of the vector and graph databases rather than falling back to context-blind regex searches. The `.prompt` file is **universal and tool-agnostic**, working with any LLM client that reads codebase directives.

---

## 🤝 Contributing

Contributions are welcome! Please ensure:
- All code passes `cargo clippy` and `cargo fmt`
- No new `unsafe` code (`unsafe_code = "deny"` at crate level; one audited exception in `src/utils/mod.rs` for corporate proxy CA bundle injection, documented via `#[expect(unsafe_code, reason = "…")]`)
- Changes are compatible with Rust 2024 edition
- All new functionality includes unit tests
- Performance regressions are validated with the benchmark framework before submitting PRs

### Development & Code Quality

```bash
make check                                  # Run all local quality gates (fmt, clippy, test, dupes)

# Or run gates individually:
cargo clippy --all-targets -- -D warnings  # Must pass
cargo fmt -- --check                        # Must pass
cargo test                                  # Run all unit tests
cargo dupes check                           # Code duplication check
```

### Performance Benchmarking

The project includes a three-level benchmarking framework to validate optimizations and detect regressions:

**Level 1 — Unit Benchmarks (Criterion):**
```bash
cargo bench --bench pipeline_bench          # Parse + prepare throughput per language
cargo bench --bench graph_upsert_bench     # Neo4j UNWIND batching speedup (needs Neo4j)
cargo bench --bench channel_backpressure_bench  # Bounded channel overhead
```

**Level 2 — E2E Integration Benchmarks:**
```bash
# The build to compare with: here the last release, for Linux
gh release download --repo raultov/knot --pattern knot-x86_64-unknown-linux-gnu.tar.xz --dir /tmp/last-release
tar -xJf /tmp/last-release/knot-x86_64-unknown-linux-gnu.tar.xz -C /tmp/last-release --strip-components 1

# Builds the checkout, then times full indexes with both builds in turns (--focus knot: that suite only)
./tests/benchmark_e2e.sh --base /tmp/last-release --output-dir /tmp/perf_results

# Fails when a suite is over the tolerances, and when one was not compared
scripts/compare_perf_metrics.sh /tmp/perf_results
```

No baseline is stored: the times of another machine tell little. Both builds
index the same trees into the same databases, one after the other, and a suite
is judged by the median of its rounds (3, or `PERF_ROUNDS`). The suites are the
E2E fixtures of `rust`, `java`, `kotlin` and `python`, and `knot`, a part of
knot's own sources with about 1,250 entities. One fails when it takes over 20%
and 1 s longer, or over 15% and 100 MiB more memory. A slowdown that is worth
its price needs larger tolerances (`.perf_metrics/threshold_tolerances.json`)
until the next release.

**Level 3 — Token Efficiency Benchmark:**
```bash
# Measures knot tool output vs grep + file reads on indexed repositories
python3 scripts/token_savings_benchmark.py \
  --config scripts/token_savings_tasks.json \
  --save-json .perf_metrics/token_savings.json
```

Unlike levels 1 and 2 (which measure indexing throughput), this one measures the
*consumer* side: how many LLM tokens an agent spends to answer a question with
knot versus by reading source files. Requires `rg`, a built `knot` binary, the
repositories in the config already indexed, and optionally `tiktoken` for exact
token counts. See [Token Efficiency](#-token-efficiency--measured-not-claimed)
for the published results.

**CI Integration:** The `test-performance` job in `.github/workflows/ci.yml` runs after all E2E correctness tests pass, compares the commit with the last release published before it and fails the build on regression.

---

## 📜 License

This project is licensed under the **MIT License**. See [LICENSE](LICENSE) for details.

---

## 🚀 Roadmap

For the full release history see [CHANGELOG.md](CHANGELOG.md).

### Upcoming

#### Long-Term Vision
- [ ] Go support
- [ ] IDE plugins (VS Code, IntelliJ, Vim)
- [ ] Language Server Protocol (LSP) integration
- [ ] Automated Code Review tool (MCP-based)
- [ ] Ruby support

---

## 💬 Questions?

For issues, feature requests, or discussions, please open a GitHub issue.
