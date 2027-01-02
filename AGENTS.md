# AGENTS.md — Knot Development Guidance

**knot** is a dual-database codebase indexer (Rust 2024 edition) that powers semantic code search via MCP. This file captures repo-specific guidance that would trip up an unfamiliar agent.

---

## Quick Commands

**Build everything:**
```bash
cargo build --release
```

**Run unit tests only:**
```bash
cargo test
```

**Run all E2E tests** (requires Docker + databases):
```bash
./tests/run_all_e2e_fast.sh
```

**Run a single E2E language suite:**
```bash
./tests/run_typescript_e2e.sh       # TypeScript (modules with dots in their name, names in a search query, results that tie)
./tests/run_java_e2e.sh              # Java (enums implementing interfaces, super calls, annotations and types written with their package, routes with comments or a `$` in them, or built from constants of one name in several types, files and modules, nested and inherited ones, those of a third file and regular expressions included, in Kotlin too, a class several modules declare)
./tests/run_javascript_e2e.sh        # JavaScript (imported, renamed and default-imported names, class fields, generators, #private members)
./tests/run_web_e2e.sh               # HTML + JSX + CSS + SCSS + hybrid (every class of a classList call)
./tests/run_kotlin_e2e.sh            # Kotlin (supertypes written through their outer type, super and !! receivers, a class several modules declare, `actual` ones included)
./tests/run_rust_e2e.sh              # Rust (split impl blocks: use super::Type, use super::*, impl super::Type; very long literals, traits implemented in other files, items nested in functions, path calls with generic arguments, calls on variables with a written type, names behind a `pub use`, the else of an `if let`, raw identifiers, the library and the binaries of a package)
./tests/run_python_e2e.sh            # Python (__init__ through the whole class hierarchy)
./tests/run_build_systems_e2e.sh     # Maven/Gradle/Jenkins/Cargo.toml (plugins without a groupId, versions nested in a PackageReference, VersionOverride, a build.gradle.kts with its functions and their callers)
./tests/run_groovy_e2e.sh            # Groovy (members after one-line methods and braces in strings, a class several modules declare)
./tests/run_cpp_e2e.sh               # C/C++ (function-like macros, T** returns, FQNs, overloads across files, files nested too deep, static functions, source files included at any depth)
./tests/run_objc_e2e.sh              # Objective-C and Objective-C++ (messages, properties, categories, calls to C and C++, MATLAB files, headers edited alone, short names, blocks opened in each branch of an #if)
./tests/run_csharp_e2e.sh            # C# (bare inherited calls, this.field receivers, nested types, a class several projects declare, in parts, constants of other files in patterns)
./tests/run_cross_lang_ref_e2e.sh    # Cross-language validation, homonyms of other languages, calls between Rust and C
./tests/run_value_calls_e2e.sh       # Calls on values, prototypes and names followed through modules, per language, Python decorators, context managers, `Self` and imports of functions included: a full index, then each file re-indexed alone
./tests/run_config_e2e.sh            # YAML/JSON/.properties config (keys as written, dots included, a tsconfig.json with comments and trailing commas)
./tests/run_k8s_helm_e2e.sh          # Kubernetes + Helm (multi-document manifests, what Pods, CronJobs and projected volumes name, resources added after those naming them, trim markers in a template, Chart.yaml only from discovery)
./tests/run_varnish_e2e.sh           # Varnish (VCL, VTC, VCC: comments starting with #, lines, ACLs and probes of other files, calls of a VMOD in any statement, through an alias, an object or another file)
./tests/run_cross_repo_dep_e2e.sh    # Cross-repo dependency linking (a consumer's CALLS kept through a full run of the library, a missing edge recreated by an unchanged re-index of either side, a module pom.xml edited alone, a root build.gradle and settings.gradle, a manifest deleted or gitignored, a Maven groupId without a dot, one inherited from the parent, one written `${project.groupId}`, a Gradle dependency commented out, a group set by a task, renamed Cargo and npm dependencies, those of some targets and optional ones, the callers in one consumer, overrides of a library's interface, a dependency on a module in each build system, the repository chosen among several, fixtures and private packages, a Gradle group edited in the root alone, what only a fixture or an example depends on, the group of `gradle.properties` edited, deleted and added alone, a library and a bundle of the version catalog, a Gradle build in Kotlin or in both languages, a build file named after its directory, the only method of a name called on a value whose type another file gives)
./tests/run_repo_scope_e2e.sh        # Repository scope selection (all / multi-repo); MCP repo_name schema, initialize websiteUrl, integral-float and huge integer arguments
./tests/run_http_clients_e2e.sh      # HTTP client calls → endpoints (HTTP_CALLS), paths built from constants of other files, whose names the client or another module declares too, and of a third file, or with a `$` in them, several clients in one file
./tests/run_incremental_e2e.sh       # Incremental re-index: modified files replaced, edges re-pointed, moved files, endpoints following constants files (static imports, Kotlin constants added later, flat Kotlin layouts, Kotlin constants named from Java, nested types, superclasses, a third file, those of their own module), DOM/CSS edges, inherited this-calls, method references and bare calls of a file re-indexed alone, .csproj following its Directory.Packages.props, Python __init__ redirects, constants declared later in another directory of the package, C++ overloads of an unchanged header, Varnish aggregators, methods moved between factories, members and typedefs given another type, a declaration moved out of a file that stays, a file deleted then restored, declarations added after their callers and signatures edited (same edges as `--clean`), superclasses replaced or deleted, default exports moved, namespaces and partial classes several files declare, Rust impl blocks of other files, C functions turned static, VCL files added after their includers, imports under another name re-indexed alone, Rust traits, visibility and extern blocks edited, objects whose methods share a name moved or swapped, modules and C# projects gaining and losing a class of one name, Rust names brought by globs of other files, Rust values whose type gains or loses a trait, values named after a class whose superclass changes, in every language, superclasses given by whole modules, classes without a name and libraries, or replaced by one of the same name
./tests/run_index_lifecycle_e2e.sh   # Discovery boundaries, state file across failed/renamed/emptied/corrupt runs, files changed mid-run, unreadable files, --watch over directories, initial-run edits and edited props files, deep globs, symlinked roots, no read of gitignored or symlinked files beyond discovery (Directory.Packages.props included), Rust crates with self-links, one crate discovery per run (getdents64 count with strace), --clean on an emptied tree, a missing --repo-path, configuration errors of knot/knot-mcp, absolute globs and deleted files resolved against the CWD, unless KNOT_REPO_PATH names a checkout elsewhere, [Progress] lines per stage (parsing, entities counted once written, relationships) and the per-batch write lines at DEBUG, the same vectors in batches of any size, ':' in repository names and paths, a zero batch size or ingestion concurrency, the model marker of an unchanged run, knot's exit on a closed stdout pipe, .gitignore without .git, ignore files above a git work tree, --watch beside an unreadable directory, a ~/ model cache, a Qdrant collection switched or lost, files put back after a failed run, a last file deleted while the collection is switched, knot without a model, several first runs on one new collection, the root as --path, runs of one directory waiting for one another, names too long for Neo4j and what refers to them, the BGE runbook from .env.example, RUST_LOG in the .env file, a model download cut off or from a server with a private CA
```

**Quick Commands:**

```bash
make check                           # Run all quality gates (fmt-check, clippy, test, check without default features, dupes, E2E lint, agent-skills bundles)
make e2e                             # Run all E2E tests (requires Docker)
make check-all                       # Run quality gates + E2E integration tests
cargo clippy --all-targets -- -D warnings  # Must pass
cargo fmt -- --check                        # Must pass before commit
cargo fmt                                   # Auto-fix formatting
cargo dupes check                           # Duplication check (must pass)
cargo dupes report                          # Detailed duplication report
```

---

## Architecture Overview

### Three Binaries
| Binary | Purpose | Feature Flag |
|--------|---------|--------------|
| `knot-indexer` | Parses code, builds indexes (Qdrant + Neo4j) | `indexer` (default; gates this binary only — fastembed/ort/tokenizers are regular dependencies, and `cargo check --no-default-features` must pass, issue #97) |
| `knot` | CLI tool for search/explore/callers | always built |
| `knot-mcp` | MCP server for LLM integration | always built |

### Entrypoints
- `src/bin/knot-indexer.rs` — Main indexing pipeline
- `src/bin/knot.rs` — CLI tool (search/explore/callers/deps commands)
- `src/bin/knot-mcp.rs` — MCP server (exposes tools to LLMs)
- `src/lib.rs` — Shared library (modules: `pipeline`, `db`, `mcp_tools`, `cli_tools`, etc.)

### Language Parsers
Located in `src/pipeline/parser/languages/`:
- `java.rs`, `typescript.rs`, `javascript.rs` (via tree-sitter)
- `kotlin.rs` (tree-sitter-kotlin-ng v1.1.0); `kotlin/text.rs` blanks or renames, byte for byte, what the grammar cannot read (`parser/hidden.rs`). A new gap of the grammar goes there, with a test
- `rust.rs` (tree-sitter-rust v0.24) — Supports macros, type aliases, constants
- `python.rs` (v0.9.3) — Full async/decorator/type hint support
- `groovy/` (v0.10.3) — Lexical parser: `tokens.rs` (words, literals and symbols; comments and the text of strings are left out; it reads the Gradle files in Kotlin too), `declarations.rs` (types, members, script functions and variables, in one pass), `refs.rs`, `accessors.rs`, `capture.rs` (tree-sitter hook, unused), `utils.rs`, `tests.rs`
- `cpp.rs` and `cpp/` — C and C++, one parser: `text.rs` gives the grammars a text without what they cannot read (`macros.rs`, `conditionals.rs`, `arguments.rs`, `gaps.rs`, all working on `tokens.rs` and `state.rs`), nor the assembler of a header (`Code::without_assembler`), `declarations.rs`, `references.rs`
- `cpp/objc.rs` and `cpp/objc/` — Objective-C (`objc`, `objcpp`), read by the C++ grammar: `text.rs` writes a source as C++ on the same bytes, `messages.rs` reads messages, selectors and methods from the tokens, `objc.rs` tells from the source what a node of the tree is. Names, selectors and signatures always come from the source, never from the text the grammar reads. FQNs use `::` (`Motor::startWithSpeed:`), those of a category's members included
- `csharp/` (tree-sitter-c-sharp 0.23) — C# classes/interfaces/structs/records/enums, members, namespaces; FQN `<namespace>.<Type>.<member>` across file-scoped and block forms. A `using` written in a namespace is recorded once for each namespace around it, the innermost first, since only the resolver knows which one exists (`fqn.rs::add_using`). A `using static` is recorded once, after the namespace it is in (`ImportScope::static_usings`), and `named_types.rs::type_used` takes the first class that exists, never one by the end of its path (issue #298). A name alone in a pattern (`case Limit:`, `x is Limit`) is a `ReferenceIntent::PatternReference`, since only the resolver knows whether another file declares a constant or a type of that name: `named_types.rs::constant_in_pattern` looks in each scope, the innermost first, and `x is Limit` is a type before any constant (issue #307)
- `html.rs`, `css.rs` — Web stack support
- `toml.rs` (v1.2.5) — Cargo.toml parser (package, deps, features, workspace)
- `yaml.rs` (v1.2.5) — Generic YAML config parser (recursive walk, max depth 10); `parse_with_key_texts` gives the keys as written (`0x1F`, `True`), Helm's `values.yaml` included (issue #233)
- `json_config.rs` (v1.2.5) — JSON config + package.json special handling. What is no strict JSON is read again without its comments and trailing commas, which TypeScript accepts in a `tsconfig.json` (`strict_json`, issue #315)
- `properties.rs` (v1.2.5) — Java .properties: `written_properties` is the only reading of such a file, which the entities and `property(source, key)`, a value as Java reads it, start from (issue #310)
- `kubernetes.rs` (v1.2.5) — K8s manifest parser (Deployment, Service, ConfigMap, etc.). `pod_spec` finds the pods of a workload, those of the jobs of a CronJob and the Pod itself: whatever reads a container or a volume starts there (issue #314)
- `helm.rs` (v1.2.5) — Helm chart parser (Chart.yaml, values.yaml, templates)
- `varnish/` — VCL, VTC and VCC, by hand: `lexer.rs` gives every token its line and leaves the comments out (`#`, `//`, `/* */`), `vcl.rs` reads a body as one run of tokens whatever holds them, so that a call counts in any statement (issue #318), and `dialect.rs` leaves out the files of Fastly by what starts a statement, never by a word of a comment or a string
- `xml.rs` — Maven pom.xml parser (extended with ProjectIdentity extraction); every coordinate goes through `expanded`, which gives the expressions of the project and its properties their value (issue #270)
- `gradle.rs` — Gradle parser of `build.gradle` and `build.gradle.kts`, one for both: everything is read from the tokens of the file (`groovy/tokens.rs::Code`, told its `Language`, issue #309), never line by line, since a block may set another `group` (issue #273). A Kotlin script stays a Kotlin source: `parser/gradle_files.rs::entities_of_script` adds what it declares to Gradle, and tells the build file of a project from the other scripts, which have no identity. What a build file takes from other files it asks of `Around`, which `gradle_files.rs` answers: the group and the version of the build files above, in either language (`FileCtx::told_above`, issue #296), else of the `gradle.properties` beside it, else of the one at the root of its build, where the nearest settings file is (issue #310), and the names of the version catalog there (`gradle/catalog.rs`, issue #309)

Each module extracts `ParsedEntity` (name, kind, signature, docstring, FQN) and references (calls, extends, implements, references).

The class contexts of the generic extractor (`parser/context.rs::compute_fqn_and_context`) make the innermost class containing an entity its enclosing class, and a dot-qualified FQN carries every enclosing class, outermost first (`qa.Outer.Worker.execute`, Python `Outer.Worker`, issue #115). C# replaces that FQN with its namespace and type ancestor walk; Groovy keeps its own scopes, from the braces among its tokens: those of a string, a `"""` block or a pattern are text (issue #228).

`parser/declared_types/` is what a file tells of the types of its names, one module per language over a table by position (`table.rs`). It gives the calls their receivers: the type (`qa.Repo`), a chain (`Request.builder()`), the text of a name it cannot tell, and in JavaScript and TypeScript, after a `=`, the function giving the value (`clock=makeClock()`, `=useCopy()` for a destructured part) or the lines of the object it is (`api={3-9}`, `{3-9}this.store` for one in a class field). A name ending with `.*` tells what an object or a prototype is made of (`languages/javascript/parts.rs`, issues #246, #253), the parts whose methods hide those of the others first (`Had`): `valve.*=base`, `events#EventEmitter` for the export of a module, `{3-9}` for the object on those lines a prototype is given and `run{4-6}` for each function written in it, `<Tank>` for a name of a script the file does not declare, `?` when unknown. Their lines are no declaration for `rebind`: `with_owners` turns them into the owner of the methods written there. `declared_types/items.rs` lists the containers whose items have a type (`all[]`), and what reads one or gives the same container (`Gives`): a container it does not list holds nothing known. `declared_types/facts.rs` records what the file tells of its members, functions and constants on their entities (`ParsedEntity::value_types`, issue #235), in the form `models/value_types.rs` documents, with the imports the types need. When a file does not tell the type of a receiver, the receiver holds after a `=` what it is read from (`u=Reply.getUsage()`), in every language. `parser/passed.rs` tells the functions handed over as values (`ReferenceIntent::PassedFunction`, issue #237). The receiver of the call a Python decorator makes starts with `@` (`models::DECORATOR_RECEIVER`, issue #267): it binds by the type of its object, never by the name of the method alone.

`parser/settle.rs` ends with the references of a file: type parameters, aliases, an entity naming itself. The names and FQNs leave the parser no longer than the indexes of Neo4j hold (`parser/long_names.rs`, `db::graph::MAX_RANGE_KEY_BYTES`, issue #291). A long name is shortened in the text every parser reads (`files::decode_source`, `long_names::shorten_names_in`, issue #305): read a source with `read_source`, never `fs::read_to_string`, or its long names are not those of the index. Every parser reads the text `parser/mod.rs` decodes (UTF-16, NUL bytes).

### Data Flow
```
Code Files (100+ languages)
    ↓
Tree-sitter Parsing (src/pipeline/parser/)
    ↓
Entity Extraction + Reference Graph Building
    ↓
Parallel Streams (MPSC channels for CPU/IO overlap)
    ├→ Qdrant (vector embeddings for semantic search)
    └→ Neo4j (graph relationships for call chains)
```

### Resolver
`src/pipeline/ingest/resolve/` gives each reference its target. A rule belongs to one file:
- `receivers.rs` — a call on a value, a type or a module, in every language but Rust; `chains.rs` (builders), `standard_methods.rs` (the methods of standard libraries, never bound by name alone)
- `told.rs` — the type of a value read from another, followed from file to file by the facts of `value_types` (issue #235); `type_of_value` is asked before any guess by name. The other names of C++ types (`::Engine=Motor`) are there too, and `cpp.rs::type_named` follows them (issue #240)
- `bare_calls.rs` — `open()`; `locals.rs` (functions and classes declared in a body, seen in their block)
- `modules.rs` — what a name of a JavaScript, TypeScript or Python file stands for, through imports and re-exports; `module_paths.rs` (specifiers, npm packages), `python_modules.rs`
- `named_types.rs`, `hierarchy.rs` — the type a path names, and its supertypes
- `projects.rs` — the types several projects of a repository declare under one FQN, in Java, Kotlin, Groovy and C# (`LanguageFamily::has_types_by_project`, issue #289). A project is the directory holding `src`, or that of a `.csproj`. A type goes with the file whose code names it (`SeenType`), and code sees the one of its own project, else the nearest: `ResolutionContext::declared_as` and `callable_from` leave out the others, whose supertypes are apart too (`ResolutionContext::supertypes`, by UUID). Never take the first of an FQN from `fqn_to_uuid`. Only a C# extension method is seen from every project, and so are the C# files under no `.csproj`
- `varnish.rs` — the ACL, probe, backend or subroutine a name of VCL is, in any file, the nearest first (`declared`, issue #316), and the function or method of a VMOD a call is of: only that of its receiver, which its file tells (`models::VMOD_RECEIVER`, `vcc:std`) or another one of the program, by the `value_types` of its imports and objects (issue #318)
- `cpp.rs` — the lookup of C and C++; `rust_calls.rs`, `rust_paths.rs`, `rust_targets.rs` (the crates of a package), `trait_impls.rs` — Rust
- `source_tests/` — the edges of small source trees (`test_utils::edges_of_tree`), by subject, and those into other repositories (`edges_to_libraries`, in `libraries.rs`). A wrong or missing edge gets its case there first

---

## Rust FQN Canonical Format

All Rust entity FQNs are anchored at the owning crate and module path:

```
<crate_name>::<module_path>::<EntityName>
<crate_name>::<module_path>::<Type>::<method>
```

- **Crate name**: `[package].name` from `Cargo.toml` (dashes → underscores).
- **Module path**: Derived from file path relative to `src/`:
  - `src/lib.rs`, `src/main.rs` → root (no suffix)
  - `src/foo.rs` → `foo`
  - `src/foo/mod.rs` → `foo`
  - `src/foo/bar.rs` → `foo::bar`
- **Methods of an imported type**: an impl block whose self type a `use` of its module imports from the crate (`use super::Model; impl Model` in `src/model/ops.rs`) takes the type's module: `<crate>::model::Model::run`, with that `enclosing_class_fqn` (`rust/names.rs`, issue #91). So does a self type written as a path (`impl super::Model`) or one the module does not declare and a glob import brings (`use super::*;`; with several crate globs, the one of `super`) (issue #107). `rust/items.rs` lists the items of a file and what each scope imports, `rust/names.rs` tells the path a name denotes from there. A method a trait defines is named after the trait
- **References and path calls**: the names of a file are paths (`rust/names.rs`), which `qualify_rust_fqns` anchors with those of its entities (issues #146, #150): a `TypeReference` a `use` binds or written as a path becomes the type's FQN (`use crate::beta::{Config}` → `<crate>::beta::Config`), a function or macro named without a receiver a `ReferenceIntent::RustPathCall`, inside macro bodies too. A path may have several FQNs, separated by `|`, the likeliest first; `*` is a glob import and `?` a name nothing in the file brings. `rust_paths.rs::WrittenPath` finds the declaration: exactly that one, or the only one of the crate the path starts in, never one by its name alone when the path starts with no crate of the index (`serde_yaml::from_str::<T>()`, issue #202). A call or macro belongs to the innermost entity whose lines hold it, the items nested in a function body included (issue #201). Names are read with `rust/text.rs::node_text`, never `utils::node_text`, so `r#type` is `type` (issue #302). Until `fqn.rs` anchors them, paths through a module of another file start with `mod;` (`uses::FILE_MODULE`), since `mod` may be a name
- **Trait implementations**: `impl Store for Disk {}` may be in another file than `Disk` and `Store`, so the `IMPLEMENTS` edges of Rust types are not resolved with the batch's references (issue #198). Each Rust file records its blocks on its first entity (`ParsedEntity::trait_impls`, `<trait path> for <type path>`), and after every run `resolve/trait_impls.rs::link_trait_impls` creates and deletes what differs between the blocks of every file and the edges stored. It deletes nothing while a file has not recorded its blocks (one indexed by 1.33.1 or earlier)
- **Facts of a file**: what a Rust file says for the calls of others sits on its first entity (`ParsedEntity::rust_file`, `models::RustFileFacts`): the names its `pub use` re-export, the functions it shares with other languages (`ffi_names`: `c_add` for one an `extern` block declares, `c rs_sym=qa::rs_add` for one it exports, read by `context::foreign_callers`), the methods of its traits and `impl` blocks. They are persisted, and one that changes binds again the files mentioning its names (`rebind::names_of_fact`). One that tells of an `impl` block, a `Deref` target, an alias or a supertrait also binds again the files with a value named after the type (`Mentioned::values`, told by the resolver's own `calls::types_named_after`, issue #308), or after a type used as it. A block for any type or a primitive one marks the default methods of its trait instead (`ChangedDeclarations::traits_of_any`). A method of a block marks its own name alone. A re-export is followed instead: `rebind/reexports.rs` compares where the paths of the index lead before and after the run, through `Targets`, and marks only the names that lead elsewhere (issue #303). `imported` is known for the batch only
- **Written types** (issue #206): `languages/rust/receivers.rs` follows the scopes of a file and gives a call on a variable the types its declaration writes, as a `ReferenceIntent::RustTypedCall`. `resolve/rust_calls.rs` binds it by the type, then by the traits implemented for it, and never by the method's name alone. A variable whose type is not written keeps the lookup by name (`only_value_method`): the only method called so in the file, else in the index, none for a name of `STD_METHODS`, and never one without `self` (`EntityMappings::associated_functions`). It may be one of a dependency: `rust_calls::fqn_of` has the FQNs of what those give to be called, `ResolutionContext::fqn_of` the local ones alone (issue #320). `test_utils::edges_of_repo` gives the edges of a small tree without a database: use it for a new case. An `else` is visited without the names its `if let` binds (issue #304)
- **Crates of a package** (issue #297): the library and the binaries share their FQNs. `RustFileFacts::targets` records what each file is and the files its `mod` lines name. `resolve/rust_targets.rs` gives each binary a crate name (`demo#1::helper`) that only the resolver knows and nothing stores. Nothing is split while a Rust file lacks its record (indexed by 1.40.0 or earlier)
- **Re-exports** (issue #219): `resolve/rust_paths.rs::WrittenPath` leads a path through the `pub use` of any file to the FQNs it may name. References, trait implementations and typed calls all go through it
- **Visibility**: a function or inherent method without `pub` has `internal_linkage`, and `ResolutionContext::is_callable_from` keeps it to its module, those below it and the files a `#[path]` or `include!` compiles there (recorded in `included_sources` by their repo-relative paths, those of C and C++ by their file names)
- **Fixtures** without `Cargo.toml`: `__fixture::<path>::Entity`
- **Loose files** without crate root: `__loose::<filename>::Entity`

Crate discovery maps each `.rs` file to its nearest `Cargo.toml` ancestor. It runs once per parse run (`parser/run_files.rs`, issue #95), on the `Cargo.toml` files discovery lists, so it never follows symlinks (issue #87) nor reads a gitignored manifest. Each Rust file records the crate it was qualified against as a `rust-crate:<manifest>=<crate name>` dependency (`state::RUST_CRATE_DEPENDENCY`, `RunFiles::record_rust_crate`, issue #147): `classify_files` re-parses it when that manifest declares another name or is deleted, or when a manifest declaring a name is added nearer to the file (`state::crate_dependency_changed`); a version bump re-parses nothing. The `index_state.json` carries a `version` field; opening a v1 state file forces a full re-index automatically.

---

## Testing Strategy

### Philosophy
- **BDD**: E2E tests written **first**, must fail before logic implemented
- **TDD**: Unit tests in parser modules before implementation
- **E2E Regression**: Every bug must have E2E case before fix
- **Scratch repositories**: a test needing a precise layout (an ignored file, a class split over files, an edit between two runs) writes it under `mktemp -d` and indexes it under its own repository name with `tests/lib/scratch_repo.sh` (`scratch_index`, `scratch_callers`, `scratch_rows`, `scratch_expect`, and `scratch_expect_every_run` for what a full index and a file re-indexed alone must both give) instead of growing `tests/testing_files`
- **No `unsafe`**: All code must be safe Rust (enforced by `unsafe_code = "deny"` in `Cargo.toml`). One audited exception exists in `src/utils/mod.rs` for `std::env::set_var("SSL_CERT_FILE")`, documented via `#[expect(unsafe_code, reason = "…")]`.

### Unit Tests
Located inline in source modules. Example: `src/pipeline/parser/languages/rust.rs#1234`.

```bash
cargo test                          # All unit tests
cargo test --lib pipeline::parser   # Specific module
cargo test -- --nocapture          # With stdout
```

### Ignored Tests
The tests needing a database are `#[ignore]`d. They run against the E2E databases, never the developer's index, since some of them write: they connect through `connect_test_db()` (`db::graph::test_utils`) and `connect_test_qdrant()` (`db::vector::test_utils`), which read only the variables below, not `KNOT_NEO4J_*` nor `KNOT_QDRANT_URL` (issue #196). A new test does the same, so that no credential is written in the code (CodeQL reports it).

| Variable | Default |
|----------|---------|
| `KNOT_TEST_NEO4J_URI` | none |
| `KNOT_TEST_NEO4J_USER` | `neo4j` |
| `KNOT_TEST_NEO4J_PASSWORD` | none |
| `KNOT_TEST_QDRANT_URL` | none |

`tests/e2e_db.sh up` prints them. The tests fail naming the one that is missing: a default address could be that of another project's databases.

```bash
eval "$(./tests/e2e_db.sh up)"
cargo test --lib -- --ignored --test-threads=1 db:: pipeline::ingest
./tests/e2e_db.sh down
```

### E2E Tests
Scripts in `tests/`:
- Test fixtures in `tests/testing_files/` (real code samples)
- Each script validates both MCP server and CLI tool identically
- Require `docker compose` with Qdrant + Neo4j running
- Use `docker-compose.e2e.yml` (ephemeral test databases)

**Critical**: the databases belong to the checkout, not to the machine. `tests/lib/e2e_db.sh` gives each checkout its own Compose project (`knot-e2e-<checksum of its path>`) and picks free ports for each run, so that runs of several checkouts, knot-server's suites and the developer's databases never touch each other:
- A script takes the addresses and the container names from it (`E2E_NEO4J_URI`, `E2E_QDRANT_URL`, `E2E_QDRANT_REST_URL`, `E2E_NEO4J_CONTAINER`, `KNOT_E2E_*_PORT`), never fixes a port or a name, and never stops a container that is not its own. `tests/lint_e2e_scripts.sh` checks it.
- By hand, start and remove them with `./tests/e2e_db.sh up` and `down`. `docker compose -f tests/docker-compose.e2e.yml` fails without the project name and the ports it sets.
- One run at a time per checkout: a second one stops with an error. Use another checkout (`git worktree add`) to run two.
- `run_all_e2e_fast.sh` runs suites at the same time, in lanes with databases of their own (`KNOT_E2E_JOBS`). They share the checkout: a suite indexes and writes only directories that no other one uses (its own under `testing_files/`, `tests/.e2e_<suite>_*` or `mktemp -d`). A new suite goes in `SUITES` of that script, by its duration, the slowest first.

### Live-Index Rank-Recall Harness (opt-in)
`tests/run_rank_recall_live.sh`:
- NOT part of `run_all_e2e_fast.sh`; it measures the search ranking
  contract against a **live, already-indexed** knot instance (the
  developer's own Qdrant/Neo4j and indexed repositories).
- Skips with exit 0 when `KNOT_NEO4J_PASSWORD` / the release binary /
  `python3` / the listed repositories are missing — it never fails a
  Docker-less run.
- Run it whenever a change touches `search_hybrid_context` ranking or
  recall; rows marked `must` fail the run, rows marked `info` only report
  measured positions (documented-unreachable cases included by design).

### Live-Index Cosine-Window Harness (opt-in)
`tests/measure_entrypoint_cosine.sh`:
- Companion diagnostics to `run_rank_recall_live.sh`; measures the raw cosine
  similarity vs. window cutoff for benchmark queries against a live index.
- Run to regenerate `docs/measurements/` artifacts:
  `./tests/measure_entrypoint_cosine.sh --out docs/measurements/entrypoint_cosine_baseline.md`
- Exits non-zero if all measured queries fail, preserving existing measurement files.

### Running Specific Test
```bash
# Single language (rebuilds binaries if needed)
./tests/run_rust_e2e.sh

# Subset of unit tests by regex
cargo test parser::languages::rust::tests::test_struct -- --nocapture

# With output
RUST_LOG=debug cargo test --lib parser::languages::rust -- --nocapture
```

---

## Repo-Specific Constraints & Quirks

### Rust Edition: 2024
This project requires Rust 1.94+, the minimum of fastembed 9, for the unstable 2024 edition features. Standard 2021 features will not work.

`rust-toolchain.toml` pins the compiler to **1.100.0** (`rustfmt` and `clippy`
included). Cargo resolves that file before the rustup default, so local builds,
the GitHub workflows and `dist build` all use the same compiler. Keep it in sync
with the Dockerfile build stage (`rust:1.100-slim-trixie`) and with the
`dtolnay/rust-toolchain@1.100.0` pins in `.github/workflows/`.

```toml
# Cargo.toml
[package]
edition = "2024"
```

### Build Artifacts to Ignore
- `target/` — Compiled binaries, intermediate objects
- `.knot/` — Index state (`index_state.json` file for incremental indexing), the lock of the run going on (`index.lock`) and fastembed model cache (`fastembed_cache/`)
- `.e2e_*` — Ephemeral test databases (cleaned up by `run_all_e2e_fast.sh`)
- `tests/.e2e.lock` — Held by the E2E run in progress in this checkout
- `node_modules/` — Only for tree-sitter-groovy npm package

### Database Dependencies
**Indexer (`knot-indexer`) requires:**
- Qdrant (default: `http://localhost:6334`) — vector search
- Neo4j (default: `bolt://localhost:7687`) — graph relationships

**Start via:**
```bash
docker compose up -d
# Reads config from ~/.config/knot/.env (copy from .env.example first)
```

knot-server's stack and that of another checkout publish the same ports: `docker-compose.yml` lists the variables that give this one its own (a `.env` beside it).

**Environment variables** (CLI arguments take highest priority, then env vars, then `~/.config/knot/.env`):
```bash
KNOT_REPO_PATH=/path/to/repo
KNOT_NEO4J_PASSWORD=<required>
KNOT_QDRANT_URL=http://localhost:6334
KNOT_NEO4J_URI=bolt://localhost:7687
KNOT_CUSTOM_CA_CERTS=/etc/ssl/certs/bundle.pem  # Corporate proxy
RUST_LOG=info  # debug, info, warn, error
```

### Incremental Indexing
Default behavior: only re-parses changed files. Tracked via `.knot/index_state.json` (SHA-256 hashes).

One run at a time in a directory: `run_pipeline_inner` holds a lock on `.knot/index.lock` until the state is saved (`run_lock.rs`, issue #290), and reads the state file again once it has it (`IndexState::read_again`), since another run may have saved it meanwhile. Two directories indexed under one repository name are not kept apart.

Database `file_path` values are repo-relative, while discovered paths live under the repo root: always convert with `to_repo_relative` before deleting by path (issue #53). Entity UUIDs include the start line, so a modified file's entities are deleted and re-created (a repository name or file path holding a `:` has the parts of its UUID text length-prefixed, under its own namespace, `models::EntityIdentity`, issue #133; every other entity keeps `{repo}:{path}:{fqn}:{line}`); `clean_stale_data` captures the edges from other files into them and the runner re-points them after ingestion (`src/db/graph/incoming.rs`), those with one FQN, kind and signature by their place among them (`IncomingEdge::place`, `Declaration::place`). An edge whose target its file no longer declares follows it to a re-indexed file newly declaring it, else to any file declaring it (never for `MODULE_BOUND_LANGUAGES`, whose references are bound through imports, issue #176); one of another repository stays on a target whose signature was edited when the parameter types are the same or it had no overload before nor after (`incoming::redeclared_as`, issue #193), and one of another repository whose target is declared nowhere is recorded as `(source)-[:LOST_EDGE {rel_type}]->(:MissingEntity)` and tried again by every later run, until the source is re-indexed, which deletes the record with it (issue #182). Neither label nor type may be listed by a query: match `:Entity` on both ends.

The repository's own unchanged files are bound again by `src/pipeline/rebind.rs` (issues #192, #193): `DeclaredBefore` reads the declarations and supertypes of the files to re-index before they are deleted, `ChangedDeclarations` compares them with what the run indexed (start lines aside), and the unchanged files whose text mentions a changed name, or imports a changed JavaScript/TypeScript module, are parsed (never embedded nor written, their UUIDs being the graph's) and join the resolution. `rebind::keep_new_edges` then writes only the edges that differ from the stored ones. A VCL file is mentioned by its file name, not by the path it is declared under (issue #203). The types files tell are compared apart from the declarations (`DeclarationExt::told_types_in_files`, `ChangedDeclarations::add_told_types`), so that a private field given another type binds again the files naming the field, not those naming its class. A method of an object and a function declared in another one carry what holds them (`Declaration::owner`, issue #242). A changed type is followed down to its subtypes, and a name to what a file gives others from it (a re-export, a default export, an alias, a wrapper), by `rebind/given.rs`. A call on a value of no written type goes to the class it is named after, so a type added, removed or given other supertypes binds again the files with a value named after it or after a subtype, in the languages of its family (`ChangedDeclarations::rebase_values`, issue #313). What has no name others know, stored as `default` or `<anonymous>`, marks no file by that word (`rebind::is_named`): its module tells those importing it. A supertype written as before may be another one of its name, `import save.Base` for `load.Base`: only the edge tells, so `Rebinding::rebind_to_homonyms` compares the supertypes stored before the run with those it linked, in a second pass over the files left aside (`runner::resolve_with_rebound`). `rebind/test_utils.rs::rerun` compares an incremental run with a full one on a small tree, without a database: a file left aside, or bound for nothing, gets its case in `rebind/value_tests.rs` first. `IndexState::begin_run` records an unfinished run, after which every name of the batch counts as changed, and gives the files of the run a hash no content has, so that the next run indexes them again whatever became of them (issue #210). A new kind of reference resolved by something else than a name written in the source file needs its own trigger there; a new edge type no name produces goes into `UNNAMED_EDGES`.

Several entities may share an FQN or a name (a C# namespace or `partial` class, overloads, a class of two Python modules). The resolver keeps them by file path, then start line, then kind, the local ones before a dependency's (`resolve::DeclarationMaps::order`, issue #195), and takes the first that the project of the caller sees (`projects.rs`, issue #289): never choose by UUID, which changes with the start line, nor by the order files were parsed or rows read. A member lookup prefers the caller's own file (`calls::lookup_local_fqn`). In `OVERRIDES` linking a C# type is its repository, its FQN and its project, whatever part declares it, and any other type those and its file (`overrides::Declared::type_key`). `CONTAINS` edges are made once every batch is written (`runner::link_members_of_run`), since batches are written concurrently and a member may be in another file than its type; an incremental run also links the re-indexed types to their members in unchanged files. `Projects::members` tells the files that may declare the type of a member: its own in the JVM languages, those of its project in C#. A `.csproj` added or removed links every C# member anew, and binds every C# file again (`DeclaredBefore::has_other_csharp_projects`, issue #289). A C or C++ function with internal linkage defined in a source file (`ParsedEntity::internal_linkage`) is a candidate only for calls of its own file and of those compiled with it through `#include "x.c"` (`ParsedEntity::included_sources`, on the first entity of the file, a `<module>` one when it only holds `#include`s; `ResolutionContext::is_callable_from`, issue #200), at any depth (issue #212). A file whose `#include`s of source files changed has every file compiled with those it names bound again (`ChangedDeclarations::compiled`, `follow_included`). A call binds only to the languages its file can call (`models::LanguageFamily`, `ResolutionContext::is_of_callable_language`, issue #205): a new extension needs its family there, and a test fails without one. No call names a task or a plugin of a build, and neither binds files again (`UNREFERRED_KINDS`, issue #309).

The state file is per directory and records `repo_name`: the runner drops the tracked hashes when they belong to another repository name (issue #64) or when the databases are not those it describes (`runner::databases_replaced`): no `:Repository` node in the graph (issue #57), one naming another Qdrant collection, or a collection without a vector of a repository the graph holds (issue #199). A run that dropped the hashes wipes the repository even when no file is left (issue #214). It deletes the file before any wipe (`--clean` or a full index) so a run failing after the wipe cannot leave a stale state behind (issue #59). Discovery reads regular files only (no symlinks, issue #58) and skips `.knot/` (issue #60); it follows the ignore files of the tree alone, from the root of its git work tree down (`input::work_tree_root`), or its own without git (issue #188). The `ignore` crate takes the `.ignore` files of every directory above the start of a walk, or of none, so the walk starts at that root and reads only what leads to `repo_path` (issue #295); one that its own repository ignores is listed by `input::files_of_ignored`. Method-level `OVERRIDES` linking runs on the batch plus the supertypes outside it read from the graph (`src/db/graph/supertypes.rs`, issue #61), every declaration of a C# one since each may write supertypes of its own, those of the repositories in scope included, a library's interface being one (issue #224). Every entity read from the graph keeps its kind in the resolver (`EntityMappings::target_kinds`), so `Extends`/`Implements`/type references resolve to types outside the batch (issue #67), DOM/CSS references to ids and classes outside it (issue #88), and member accesses and JavaScript bare calls give the edges a `--clean` run gives (issue #96). The resolver's `extends_map` starts from the graph's `EXTENDS` edges (`EntityMappings::extends_map`), the batch's replacing those of the types it re-parsed, so a hierarchy walk goes past a type outside the batch (issue #89). The local entities outside the batch are also known by file, FQN and signature (`EntityMappings::local_entities`, `resolve::DeclarationMaps`): their overloads are told apart by arity as the batch's are (issue #112), and a Python class outside the batch is redirected to its `__init__` (issue #103). A local entity keeps its FQN in `fqn_to_uuid` over a dependency repository's entity with the same FQN (`EntityMappings::from_rows`, issue #119). The batch's `extends` parents are the FQNs their `EXTENDS` edges resolve to (`LookupMaps::supertypes_of`, in rounds: a nested type may name its supertype by what its outer type inherits), a simple type name resolving in the scopes enclosing the referencing entity first (`resolve::type_in_enclosing_scopes`), and a Java or Groovy member's enclosing type is read from its FQN (`resolve::enclosing_type_fqn`), so a hierarchy walk never crosses into a same-named type of another package (issue #118). A receiver type keeps its outer types (`Outer.Zeta`), and is the one the caller's file pins (`named_types::named_type`, issue #126); a class call is redirected to the `__init__` found from the class's FQN, not its simple name (`redirect_class_call_to_constructor`, issue #127). A `super` call of Java or Kotlin keeps in its receiver the type it starts from, `super<Left>` for a supertype and `super@Outer` for a type around the call, or for a supertype when none around it has that name, since Java writes both alike (`Left.super.m()`); it is never bound by its name alone (`calls::resolve_super_call`, issues #221, #227). A dotted receiver tries its suffixes of two segments or more, longest first, as the declaring type before its last segment alone (`calls::receiver_type_paths`, issue #132).

The state records the hash of the bytes the parser read (`ParseCallbacks::on_file_read`, `IndexState::update_files`), never re-reading files at the end of a run (issue #66). An unparsable state file is treated as missing, and `IndexState::save` writes a temporary file renamed over the old one (issue #70). Watch mode ignores access events, since every run opens the files it hashes and lists the directories it walks, and reacts to directory paths through `is_relevant_change` (issue #69), and to the `application*` / `bootstrap*` files the HTTP links are computed from, indexed or not (`http_endpoints::is_app_config_file`, issue #148). `knot-indexer --watch` starts its `RepoWatcher` before the initial run, so a change saved during that run is queued (issue #77). A recursive watch fails as a whole on an unreadable directory: `watch::watch_tree` then watches its ancestors one by one (`partly_watched`), their other subdirectories recursively, and `watch_new_directories` those added to them later (issue #189). Cross-repo linking deletes a repository's `DEPENDS_ON` edges its declarations no longer resolve to (issue #68), and picks the identity among the batch's `ProjectIdentity` entities and those the graph holds (`cross_repo::identity_candidates`, issue #135). No candidate clears the identity stored on the `:Repository` node, and the edges of consumers that no longer resolve to it go (issue #185). A repository builds every `ProjectIdentity` it has: `cross_repo/builders.rs` alone tells which one a dependency is on, and `link_dependencies` gives the consumers concerned those edges (issue #296). When only manifests that `builders::is_unpublished` accepts declare a dependency, and the repository has another manifest, its edge is `FIXTURES_DEPEND_ON` instead of `DEPENDS_ON`, never one of each (`cross_repo::is_of_fixtures`, issue #311). `knot deps` lists `DEPENDS_ON` edges alone. What the code of a repository may name comes from `GraphDb::dependencies_of_scope` only, which follows the edges of fixtures from that repository alone. A declared dependency is read by the language of its manifest (`BuildDependencyRow`, `dependency_lookup_probes`), never guessed from its name (issue #186). A run with no file changed still links the dependencies both ways, records a missing model marker (`runner::refresh_unchanged_repository`, issues #136, #137), and relinks the HTTP calls when the repository's service names or context paths differ from those recorded on its `:Repository` node, since its configuration files are read, not indexed (`http_calls::link_http_calls_if_facts_changed`, issue #141). `--batch-size` and `--ingest-concurrency` must be at least 1 and at most what a tokio channel of `CHANNEL_BATCHES` batches or a tokio semaphore holds (`config::bounded_count`, `MAX_BATCH_SIZE`, `MAX_INGEST_CONCURRENCY`; `runner::ensure_run_limits_in_range` for a `Config` a library caller builds, issues #134, #139), and `--rayon-threads`, when given, at least 1 and at most what a rayon pool runs (`config::max_rayon_threads`, 65535 on 64-bit targets): it is also the number of files parsed at a time, and 0 hung the run (issue #145).

A JavaScript/TypeScript file's `ImportScope::module_sources` keeps the module each binding is imported from, and `imported_names` the name a renaming import reads (`import { helper as h }`, issue #149). `modules.rs::ModuleIndex` leads both to a declaration: a relative module is its file, else the directory of its name (issue #140), an alias or a package the module `module_paths.rs` finds from the `package.json` files (their names and entry points sit on `ProjectIdentityRow::given_names`, and the alias a manifest gives a dependency on that of its `BuildDependency`, `module_paths::imported_package`, issue #265), and what a package outside the repository gives is nothing. A default import reads the name `default` (`javascript/modules.rs::DEFAULT_EXPORT`): the default export its module's file records (`ParsedEntity::default_export`, on the `<module>` entity), whatever the local name; a member of a class or of an object is no export, and a package no file (issue #230). What a function of Python imports is another name for the file, since another function may import something else under it (`models::OF_FUNCTION`, issue #269): `open$app$db$open` in `module_sources` and wherever that function, or one in it, uses `open` (`DeclaredTypes::imported`). `CallerScope::as_declared` gives back `open` where a name alone tells a target. An HTML `<script src>` / stylesheet `<link href>` links to the first entity, in source order, of the file it names from the page's directory (`html::import_target_candidates`), read from the graph after ingestion (`UpsertExt::first_entities_of_files`); the page records those files as dependencies (`html::import_dependencies`), so it is re-parsed when one changes or appears (issue #142).

A file that cannot be read is classified as modified or added, never an error: the parser skips it with a warning, so its entities go and the state forgets its hash (issue #73). `update_files` then records it in `unreadable_files` while it exists, and `classify_files` keeps it unchanged until it can be read, so an unchanged repository still reports "No files changed" (issue #82). The state records `file_dependencies`: for each file whose endpoint paths use constants of other files, every file `resolve_cross_file_constants` looked in; `classify_files` re-parses an unchanged file when one of them changed (issue #74). A `.csproj` records the `Directory.Packages.props` candidates its CPM lookup looked at the same way (`RunFiles::record_dependencies`, issue #98), and the parsed props maps are cached per parse run (`msbuild::CpmCache`, owned by `RunFiles`), never per process (issue #99). A type or a Kotlin top-level constant that the directory of its package does not have, found elsewhere or not, is recorded as `jvm-package:<package>#<name>` (`state::PACKAGE_DEPENDENCY`), matched by a changed Java/Kotlin file declaring that name in that package in any directory (issues #81, #105), and a file defining a Varnish built-in sub records `**/*.vcl` and `**/*.vtc`, so the files an aggregator spans are re-parsed together (`varnish::aggregator_dependencies`, issue #114). A Gradle build file records what it looks at (`gradle_files.rs`): at the repository root the settings files that may name its project (issue #184); for a group or a version that no build file gives, the `gradle.properties` beside it, then the settings files up to the root of its build and the `gradle.properties` there (issue #310); for a name starting with `libs.`, those settings files and the catalog, and in Kotlin the build files Gradle reads instead of it (issue #309). A Helm values file or template records the `Chart.yaml` candidates its lookup looked at, each accepted only when discovery lists it and never above the repository root (`helm::find_chart_yaml`, issue #108). So does a `Cargo.toml` taking a dependency from its workspace with the manifests that may be that one (`dispatch_toml`, issue #264); `run_files::directories` walks up for all of these and for the group of a Gradle project (issue #296). Java static imports are kept apart from type imports (`ImportScope::static_imports`, `static_wildcards`), so they resolve bare route constants without changing call resolution (issue #80). The constants lookup reads only the batch's files and those discovery lists (`http_endpoints/repo_files.rs`, `input::list_indexable_files`), never a gitignored file or a symlink (issues #85, #86), and serves the calls of HTTP clients too: an imperative URL naming a foreign constant waits for it as a `PendingUrl` (issue #190); `AppConfig::load` lists configuration files the same way, and the MSBuild lookup accepts a `Directory.Packages.props` only when discovery lists it (`RunFiles::is_listed`, issue #94), an unlisted one counting as absent. It looks in the directory of the owner's package under the same source root, then among all the files declaring the owner (`RepoFiles::declaring`: the entities of the batch, the text of the other files), for trees whose directories do not follow the packages (issue #90) and for the modules that each declare a type of that FQN: `OwnerLookup::first_declared` takes the nearest file, what the module of the name (its `src`) declares before what only others do, whatever the order of the imports, and never another module's type for a constant that the one found does not have (issue #287). Java names a Kotlin constant declared outside any type after the class of its file, which no file declares (`constants::file_class`, issue #274). What a name stands for depends on where it is written (`constants::Scope`, issue #283), as `javac` and `kotlinc` have it: it is looked for in the types around it, the innermost first, each with what it inherits and its companion, then through the single imports, then in what the file declares outside any type. The annotations of a type are outside it (`Scope::outside`). What the file does not declare stays `<NAME>` and is looked for in the other files, never taken for a homonym (issue #279): a bare name first in the types the endpoint's inherits from (`OwnerLookup::inherited`), one that starts with a type last, a type nested in another in the files of the one around it (`with_types_around`, issue #284). The value of a constant built from one of another file names it, `<Api.BASE>/root`: when the constant is of another file, that name is looked for from the type declaring it, with the imports of its file (`cross_file::Place`), and so is what this type inherits, each file adding to the dependencies (issue #286). What is found nowhere stays in the value, as it is written there, and the `<` of a regular expression is text (issue #288): the value of a constant is a list of pieces, text or the name of another constant (`http_endpoints/value.rs`), so that no text is taken for a name (issue #294). Annotations, initializers and URLs are read as text by the rules of their language (`annotation::JvmLanguage`): their comments go first (`mask_comments`, issue #272), and `literal_parts` tells what a string holds, templates being Kotlin's alone (issue #275). Edges into deleted files are captured too, and `restore_incoming_edges` re-points them at an entity with the same FQN, kind and signature in a file the run re-indexed, so a moved file keeps its callers (issue #76). A full run (`--clean`, or no state on disk) captures the edges other repositories hold into the repository before its wipe (`IncomingEdgeExt::incoming_edges_from_other_repositories`) and restores them in the same way, every file being re-indexed, so a consumer keeps its `CALLS` into a library indexed again in full (issue #125).

```bash
./target/release/knot-indexer          # Incremental (fast)
./target/release/knot-indexer --clean  # Full re-index (deletes all data)
./target/release/knot-indexer --watch  # Real-time watch mode
```

### Configuration File Indexing

By default, configuration files (`.yml`, `.yaml`, `.json`, `.properties`, `.tpl`) and
Kubernetes/Helm manifests are **not indexed**. Build-system files (`package.json`,
`tsconfig.json`, `pom.xml`, `Cargo.toml`, `Jenkinsfile`) are always indexed, and
`gradle.properties` and `gradle/libs.versions.toml` always read for the Gradle build
files (issue #310).

Use `--include-config-files` (or `KNOT_INCLUDE_CONFIG_FILES=true`) to enable config indexing:
```bash
./target/release/knot-indexer --include-config-files
```

### Deeply Nested Sources

The extraction passes recurse over the syntax tree. `extractor::extract_entities` (and the HTML dispatch) first measure the tree iteratively and refuse one deeper than `utils::MAX_AST_DEPTH` (3,000 levels): the file is skipped with a warning like any unparsable file (issue #109). Parse threads are spawned with `utils::PARSE_STACK_BYTES` (32 MiB) so every pass fits at that depth; a tree walked on another thread (the route constants of `http_endpoints/cross_file.rs`) is limited to `MAX_AST_DEPTH_SMALL_STACK`. A new recursive walk over a file's tree must run behind one of these checks, and recurse into children only: they bound the depth, not the number of siblings, 100,000 in a generated table (issue #197).

### Entity Kinds (Type System)
Each language defines entity kinds (enum `EntityKind`). Common across all:
- `Class`, `Interface`, `Trait`, `Enum`, `Struct`
- `Function`, `Method`, `Constructor`
- `Variable`, `Constant`, `Field`, `Property`

Language-specific (e.g., Rust): `Macro`, `TypeAlias`, `Union`; Groovy: `Closure`, `GroovyTrait`; C++: `CppNamespace`; C#: `CSharpClass`, `CSharpInterface`, `CSharpStruct`, `CSharpRecord`, `CSharpEnum`, `CSharpMethod`, `CSharpConstructor`, `CSharpProperty`, `CSharpField`, `CSharpConstant`, `CSharpDelegate`, `CSharpEvent`, `CSharpIndexer`, `CSharpOperator`, `CSharpNamespace`, `CSharpLocalFunction`; Objective-C: `ObjcClass`, `ObjcProtocol`, `ObjcCategory`, `ObjcMethod`, `ObjcProperty`.

HTTP endpoints (issue #33): `HttpEndpoint` (`http_endpoint`), one per `<METHOD> <path>` served by a Java/Kotlin handler.

HTTP client calls (issue #46): `HttpClientCall` (`http_client_call`), one per `<METHOD> <path>` called by a declarative Java/Kotlin client method (OpenFeign, MicroProfile REST Client, Spring `@HttpExchange`) or an imperative call site (`RestTemplate`, `WebClient`, `RestClient`; `src/pipeline/parser/http_endpoints/imperative.rs`); its signature lists the `service:` hints.

v1.2.5 additions: `CargoPackage`, `CargoFeature`, `WorkspaceMember`, `ConfigProperty`, `K8sDeployment`, `K8sService`, `K8sConfigMap`, `K8sSecret`, `K8sIngress`, `K8sNamespace`, `K8sResource`, `HelmChart`, `HelmValue`, `HelmTemplateVar`, `ProjectIdentity`.

Reference intents (enum `ReferenceIntent`):
- `Calls` — function/method invocation
- `References` — variable/type lookup
- `Extends` — inheritance (`extends`, `->`)
- `Implements` — trait/interface implementation
- `ValueReference` — variable/class passed as keyword argument or referenced by value
- `DomElementReference` — JavaScript references an HTML element by ID
- `CssClassUsage` — JavaScript uses or manipulates a CSS class
- `RoutesTo` — an HTTP endpoint routes to its handler (carries the handler UUID, set at parse time)

Relationship types (enum `RelationshipType`):
- `Calls`, `Extends`, `Implements`, `References`
- `ReferencesDOM`, `UsesCSSClass`, `ImportsScript`, `ImportsStylesheet`
- `MacroCalls`, `Contains`, `GenericBound` (Rust)
- `DependsOn` — Repository-to-repository dependency edge (v1.2.5)
- `FIXTURES_DEPEND_ON` (graph-only, no enum variant) — a repository → one that only its tests, fixtures and examples depend on (issue #311)
- `RoutesTo` — HTTP endpoint → its handler method (JAX-RS / Spring MVC, issue #33)
- `HTTP_CALLS` (graph-only, no enum variant) — HTTP client call → the endpoint it hits, `heuristic: true`; recomputed for the whole graph after every indexer run, in one transaction serialized across concurrent indexers by a lock on the singleton `:HttpCallsLock` node; accepted by the subgraph query (`src/pipeline/ingest/resolve/http_calls.rs`, `src/db/graph/http_links.rs`, issue #46)

---

## Code Quality Requirements

**All PRs must pass:**

```bash
# 1. Makefile (runs all quality gates)
make check

# Or individually:
# 1. Clippy (lint rules enforced)
cargo clippy --all-targets -- -D warnings

# 2. Format check
cargo fmt -- --check

# 3. Unit tests
cargo test

# 4. Code duplication check (ratcheted threshold in dupes.toml)
cargo dupes check

# 5. E2E tests (optional locally, required in CI)
./tests/run_all_e2e_fast.sh
```

`unsafe_code = "deny"` is enforced at crate level. One audited exception survives in `src/utils/mod.rs` for `std::env::set_var("SSL_CERT_FILE")`, documented via `#[expect(unsafe_code, reason = "…")]`. fastembed/hf-hub expose no API to supply a CA bundle, making environment mutation the only mechanism for corporate proxy support. The blocking client fastembed downloads the models with trusts Mozilla's authorities alone, whatever that variable says: when it distrusts a server, `pipeline/embed/download.rs` fetches the files with the asynchronous client of `hf-hub`, over the TLS of the system (issue #319).

### Code Duplication Policy (`cargo-dupes`)

When `cargo dupes check` fails, the conventional fix is **always** to remove the duplication by extracting a shared, parameterized helper.

Adding a fingerprint to `.dupes-ignore.toml` is tolerated **only** when unifying the code units would make the code worse, and every entry MUST carry a `reason` explaining why. Two legitimate categories exist in knot today:

1. **Literal-differentiated units** — functions whose entire semantic content lives in string literals that AST normalization erases (Cypher query builders in `src/db/graph/query.rs`). Merging them would obscure the queries.
2. **Externally-imposed boilerplate** — trait implementations whose shape is dictated by a third-party crate (`Tool::tool` declarations required by `rust-mcp-sdk`).

Raising `max_exact_duplicates` / `max_near_duplicates` in `dupes.toml` to accommodate new code is **prohibited**. The thresholds may only move downwards.

Run `cargo dupes cleanup --dry-run` after any refactor; stale ignore entries must be removed in the same PR.

---

## Common Workflows

### Adding a New Language

1. **Create parser module** → `src/pipeline/parser/languages/mylang.rs`
2. **Implement `parse_entities()` function** → Return `Vec<ParsedEntity>`
3. **Add tree-sitter grammar** → Cargo.toml dependency, `queries/mylang.scm`
4. **Write unit tests** → Test entity extraction with fixtures
5. **Write E2E tests** → `tests/run_mylang_e2e.sh`
6. **Register in pipeline** → `src/pipeline/parser/mod.rs`
7. **Update README.md** → Document language support, coverage, caveats

### Fixing a Bug

1. **Write E2E regression test** (must fail with current code)
2. **Identify root cause** → Likely in parser module or reference builder
3. **Fix in parser** → Add unit tests covering the case
4. **Verify E2E test passes**
5. **Check no regressions** → `cargo test && ./tests/run_all_e2e_fast.sh`

### Cross-Repo Dependency Linking Workflow (v1.2.5)

1. **Index libraries first** → Best practice for full call resolution
2. **Index client repos** → Auto-discovers DEPENDS_ON edges from build files (pom.xml, build.gradle, build.gradle.kts, Cargo.toml, package.json)
3. **Bidirectional linking** → Indexing **either** side creates the edge: indexing a library after its clients retroactively links those clients (reverse sweep, no consumer re-index needed); re-indexing a consumer links newly indexed libraries even with no file changes (no `--clean` required)
4. **Manual override** → Use `--dependencies` / `KNOT_DEPENDENCIES` to force linking without matching build file identities
5. **Query deps** → `knot deps <repo>` for forward dependencies, `knot deps --reverse <repo>` for reverse lookups (`--depth` applies to both directions; stale-graph empties distinguish "resolves but no edge yet" from "not indexed")

### Refactoring Parser Logic

1. **Understand call graph** → Use `find_callers` on the function
2. **Check impact** → Look at E2E tests that may be affected
3. **Update tests if needed** → BDD means tests define the contract
4. **Run full suite** → Clippy, fmt, unit tests, all E2E suites

### Cutting a Release

The release pipeline fires **one CI run per push to master** and **one Release
run per pushed tag**. To avoid duplicate CI runs during a release, the
`release: bump version to X.Y.Z` commit must include the regenerated
`Cargo.lock` in the same commit (not as a follow-up).

```bash
# 1. Bump version
$EDITOR Cargo.toml            # set version = "X.Y.Z"

# 2. Regenerate lockfile IN THE SAME COMMIT
cargo build --release         # rewrites Cargo.lock with the new version
git add Cargo.toml Cargo.lock
git commit -m "release: bump version to X.Y.Z"

# 3. Quality gate (local, fast feedback)
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test

# 4. Single push to master → exactly 1 CI run
git push origin master

# 5. Tag + push tag → exactly 1 Release run
git tag -a "vX.Y.Z" -m "Release vX.Y.Z"
git push origin "vX.Y.Z"

# 6. Publish to crates.io (requires explicit human confirmation)
cargo publish
```

**Why this matters**: if `Cargo.toml` and `Cargo.lock` are committed
separately, `cargo publish` rejects the dirty working tree and you need a
second commit + push → 2 CI runs instead of 1 during the release. Regenerating
the lockfile locally before the commit keeps the release to exactly 2 workflow
runs (1 CI + 1 Release).

Do **not** edit `.github/workflows/release.yml` directly — it is autogenerated
by `cargo-dist` on `dist init`. The file is hand-edited (v1.4.5+) to add a
`test-unit` gate; `allow-dirty = ["ci"]` in `dist-workspace.toml` keeps
`dist init` from clobbering the gate. If you ever need to regenerate the
file manually, re-add the `test-unit` job and the `needs: [test-unit]`
dependency on `plan` (the `HAND-WRITTEN ADDITION` banner in the file
itself documents the contract).

---

## Troubleshooting

### Build Fails with Rust 2024 Edition
- Check `rustc --version` (needs 1.94+)
- If using rustup: `rustup update nightly` or `rustup default stable`

### E2E Tests Time Out
- Qdrant/Neo4j may not be ready → Check `docker ps` and `docker logs`
- Run cleanup: `./tests/e2e_db.sh down` (`docker ps --filter name=knot-e2e` lists the databases of every checkout)
- Run the suite again: it starts its own databases

### Incremental Index Becomes Stale
- Delete `.knot/` and rebuild: `rm -rf .knot/ && ./target/release/knot-indexer`
- Or use: `./target/release/knot-indexer --clean`

### Clippy or Fmt Fails Before Commit
- Auto-fix: `cargo fmt && cargo clippy --fix`
- Manual check: `cargo fmt -- --check`, `cargo clippy --all-targets -- -D warnings`

---

## CI/CD

**GitHub Actions workflows** in `.github/workflows/`:
- `ci.yml` — Build + E2E (runs on push to master/main and on PRs)
- `release.yml` — Unit tests + GitHub Release (runs on push tags)
- `codeql.yml` — CodeQL code scanning of the Rust sources and the workflows (push, PRs, weekly). `tests/testing_files` and `tests/fixtures` are left out: they are samples the parsers index, not knot's code. GitHub's default setup cannot leave folders out, hence this advanced setup.

**Dependabot** (`.github/dependabot.yml`): weekly grouped Cargo and GitHub Actions updates, monthly Docker. Major versions are never proposed. These are bumped by hand, not by Dependabot:
- the minor versions of the `tree-sitter*` grammars, which change node kinds;
- the embedding stack (`fastembed`, `ort`, `tokenizers`, and `hf-hub`, which fastembed downloads the models with), which moves together and changes the stored vectors. A bump must pass the parity gate of `tools/embed-parity` (`cargo run --release -- parity` there; its own workspace, issue #160): identical token IDs, vectors within 1e-5 and identical top-10 retrieval for both supported models against the previous release. It compares the inference batches each side ships, so a change of `runner::MAX_INFERENCE_BATCH` must pass it too (issue #306). Point the harness's old side at the release being replaced. Time a full index on few cores and on many: the threads of the model, which knot keeps from spinning (`embed::text_init_options`), gain a fifth on the 4 cores of CI when they spin, and take twice as long on 16 (issue #319);
- `neo4rs`, a release candidate;
- the toolchain pins (`dtolnay/rust-toolchain`, the `rust` image), which follow `rust-toolchain.toml`.

Dependabot alerts, security updates, secret scanning and push protection are enabled in the repository settings.

**Job split (v1.4.5):**
- **CI** runs integration + performance tests on every push.
- **Release** gates the GitHub Release on unit tests (`fmt` + `clippy` +
  `cargo test` + release build). If the unit-test job fails, the tag is
  never turned into a release and no GitHub Release is created.

**CI always runs (on push to master/main and on PRs):**
1. `build-binaries` — `cargo build --release` once, uploads the three binaries
   (`knot-indexer`, `knot`, `knot-mcp`) as a workflow artifact.
2. `test-unit` (fmt + clippy + `cargo test --lib --all-features`) — runs in parallel
   with `build-binaries`; skipped on `release:` commits (those delegate to
   `release.yml`'s own `test-unit` gate).
3. `test-e2e` — `./tests/run_all_e2e_fast.sh` with `KNOT_SKIP_BUILD=1`, downloading
   the pre-built binaries from `build-binaries` instead of rebuilding.
4. `test-performance` — `./tests/benchmark_e2e.sh --base <dir>` with
   `KNOT_SKIP_BUILD=1`: the same pre-built binaries against those of the last
   release published before the commit, in turns, on the same trees and databases
   and with knot's default options. `scripts/compare_perf_metrics.sh` exits 1 when
   the median of a suite is over `.perf_metrics/threshold_tolerances.json`, and 2
   when a suite was not compared (issue #312). No baseline is stored: a slowdown
   worth its price needs larger tolerances until the next release.

**Build reuse pattern (`KNOT_SKIP_BUILD`):** `run_all_e2e_fast.sh`, every
`run_*_e2e.sh` suite and `benchmark_e2e.sh` honour `KNOT_SKIP_BUILD=1` to skip
their `cargo build --release` step, expecting pre-built binaries in
`target/release/` (or in `KNOT_BIN_DIR`). CI sets this env var in `test-e2e`
and `test-performance` to avoid rebuilding knot three times per push. Locally,
leave it unset and the scripts build normally. Suites never call `cargo`
themselves: they source `tests/lib/knot_bins.sh` and run `$KNOT_INDEXER_BIN`,
`$KNOT_CLI_BIN` and `$KNOT_MCP_BIN` (issue #55). Graph assertions go through
`tests/lib/neo4j_query.sh` (Neo4j HTTP API, `curl` + `jq`), never `docker exec`
or `cypher-shell` (issue #56). `tests/lint_e2e_scripts.sh` (in `make check`
and the CI `test-unit` job) enforces both, and runs the cases of
`compare_perf_metrics.sh` (`tests/test_compare_perf_metrics.sh`). After editing a
guide of `docs/agent-skills/`, run `scripts/build-agent-skills.sh` and commit the
regenerated `.knot-agent-skills.tar.gz` and `.knot-agent-skills.sh`: its
`--check` mode (same two places) fails on a stale bundle (issue #123).

**External databases (`KNOT_E2E_EXTERNAL_DB=1`):** set before
`run_all_e2e_fast.sh` starts, the orchestrator runs no Docker command and
leaves the databases running; each suite deletes its fixtures'
`.knot/index_state.json` before indexing so it can run again against emptied
databases (issue #57). They are expected on the ports the README lists, or on
those `KNOT_E2E_*_PORT` name.

**Release always runs (on push of a `vX.Y.Z` tag):**
1. `test-unit` (fmt + clippy -D warnings + `cargo test --lib --all-features` + `cargo build --release --all-features`)
2. `plan` → `build-local-artifacts` → `build-global-artifacts` → `host` → `announce` (cargo-dist)
   - The host job creates the GitHub Release; the announce step finalizes the entry.
   - Any failure in `test-unit` blocks all subsequent jobs.

**Maintenance warning** — `.github/workflows/release.yml` is autogenerated by
`cargo-dist` (note the `dist init` comment in the file header). Since v1.4.5
the file is hand-edited to add a `test-unit` gate. The
`allow-dirty = ["ci"]` setting in `dist-workspace.toml` makes `cargo-dist`
skip the freshness check on the file, so `dist init` and the `plan` job do
**not** clobber the hand-edits. Do not remove that setting — if you do, the
next `dist init` will silently overwrite the `test-unit` job and the
`needs: [test-unit]` dependency on `plan`, breaking the release gate.

Failure in CI = PR not mergeable. Failure in Release = tag never publishes
a release. Check `.github/workflows/ci.yml` and `.github/workflows/release.yml`
for exact steps.

---

## Key References in Codebase

- **Parser module registration**: `src/pipeline/parser/mod.rs` (dispatcher for each language)
- **MCP tools definition**: `src/mcp_tools/` (search_hybrid_context, find_callers, explore_file). `KnotMcpHandler::tools()` rewrites the derived `repo_name` property into a name-or-array union the `#[mcp_tool]` derive cannot express (`mcp_tools::with_repo_scope_schema`, issue #131); integer arguments are read with `mcp_tools::integer_arg` / `count_arg`, never `as_i64`, so `1000.0` and integers beyond `i64` are clamped like any other request (issue #130)
- **CLI command routing**: `src/bin/knot.rs` (search/explore/callers/deps subcommands)
- **E2E test structure**: `tests/run_kotlin_e2e.sh` (template for all per-language suites)
- **Docker setup**: `docker-compose.yml` (production), `tests/docker-compose.e2e.yml` (ephemeral)

---

## When to Ask a Human

- **Team conventions not written down**: e.g., naming patterns for new entity kinds
- **Release strategy questions**: e.g., breaking change policy, crates.io publishing cadence
- **Architecture decisions**: e.g., adding a new database or changing the indexing pipeline
- **External tool integration**: e.g., supporting a new language or build system

---

## AI Agent Emphasis

**CRITICAL**: This repo contains **two systems**: the indexer (builds databases) and the MCP tools (queries them). When contributing:

1. **Indexer changes** → Modify parsers, add unit + E2E tests
2. **Query tools changes** → Modify MCP handlers, update tool descriptions
3. **Both** → Update `.prompt` and `.knot-agent.md` if tool behavior changes

Use the `knot` MCP tools yourself for code exploration—this repo is designed to showcase them.
